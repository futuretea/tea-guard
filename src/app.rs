use crate::cli::{CheckArgs, Cli, Commands, InitArgs, ReportArgs};
use crate::config::{self, DocsConfig, EffectiveConfig};
use crate::engine::{docs, graph, pattern, plugin, radar, size, structure};
use crate::fs::{self, git};
use crate::lang::{self, ParsedFile, ResolverContext};
use crate::model::{
    ignore_matches_diag, is_test_path, normalize_rel_path, sort_diagnostics, AppError, CheckReport,
    Diagnostic, DiffBaseline, IgnoreDirective, ImportEdge, Language, RadarInput, RepoInitProfile,
    Severity, SourceFileMeta, StaleIgnoreEntry, UnresolvedImport,
};
use crate::output;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const UNSUPPRESSIBLE_RULES: &[&str] = &["plugin/untrusted", "meta/invalid-ignore"];

pub fn run_cli(cli: Cli) -> i32 {
    let repo_root = match resolve_repo_root(cli.root.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };

    let result = match cli.command {
        Commands::Check(args) => cmd_check(&repo_root, cli.config.as_deref(), &args),
        Commands::Report(args) => cmd_report(&repo_root, cli.config.as_deref(), &args),
        Commands::Trust => cmd_trust(&repo_root, cli.config.as_deref()),
        Commands::Init(args) => cmd_init(&repo_root, &args),
    };

    match result {
        Ok((stdout, exit_code)) => {
            if !stdout.is_empty() {
                print!("{stdout}");
                if !stdout.ends_with('\n') {
                    println!();
                }
            }
            exit_code
        }
        Err(err) => {
            eprintln!("{err}");
            2
        }
    }
}

fn resolve_repo_root(explicit: Option<&Path>) -> Result<PathBuf, AppError> {
    match explicit {
        Some(p) => Ok(p.to_path_buf()),
        None => std::env::current_dir()
            .map_err(|e| AppError::Io(format!("failed to read current directory: {e}"))),
    }
}

fn resolve_diff_baseline(
    repo_root: &Path,
    args: &CheckArgs,
    files: &[crate::model::FileSnapshot],
    warnings: &mut Vec<String>,
) -> Result<(Option<DiffBaseline>, String, Option<String>), AppError> {
    if args.all {
        return Ok((None, "all".to_string(), None));
    }
    if let Some(ref rev) = args.diff {
        let baseline = git::load_diff_baseline(repo_root, rev, files)?;
        return Ok((Some(baseline), "diff".to_string(), Some(rev.clone())));
    }
    if git::is_git_repo(repo_root) && git::has_commits(repo_root) {
        let baseline = git::load_diff_baseline(repo_root, "HEAD", files)?;
        Ok((Some(baseline), "diff".to_string(), Some("HEAD".to_string())))
    } else {
        warnings.push(
            "No Git repository with commits detected; falling back to full repository check (--all)."
                .to_string(),
        );
        Ok((None, "all".to_string(), None))
    }
}

fn is_unsuppressible(diag: &Diagnostic) -> bool {
    !diag.suppressible || UNSUPPRESSIBLE_RULES.contains(&diag.rule_id.as_str())
}

fn is_suppressed(diag: &Diagnostic, ignores: &[IgnoreDirective]) -> bool {
    if is_unsuppressible(diag) {
        return false;
    }
    ignores.iter().any(|ig| ignore_matches_diag(ig, diag))
}

fn filter_disabled_and_suppressed(
    cfg: &EffectiveConfig,
    raw: Vec<Diagnostic>,
    ignores: &[IgnoreDirective],
) -> (Vec<Diagnostic>, usize) {
    let mut kept = Vec::new();
    let mut suppressed_count = 0usize;
    for d in raw {
        if !is_unsuppressible(&d) && cfg.disabled.contains(&d.rule_id) {
            continue;
        }
        if is_suppressed(&d, ignores) {
            suppressed_count += 1;
            continue;
        }
        kept.push(d);
    }
    sort_diagnostics(&mut kept);
    (kept, suppressed_count)
}

fn run_check_engines(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    all_edges: &[ImportEdge],
    baseline: Option<&DiffBaseline>,
    plugin_ctx: &plugin::PluginRunContext<'_>,
) -> Result<(Vec<Diagnostic>, Vec<IgnoreDirective>), AppError> {
    let changed_set = baseline.map(|b| &b.changed_files);
    let ((graph_res, size_res), (pattern_res, ((structure_res, docs_res), plugin_res))) = rayon::join(
        || {
            rayon::join(
                || graph::run_graph(&cfg.graph, all_edges, changed_set),
                || size::run_size(&cfg.size, files, parsed_map, baseline),
            )
        },
        || {
            rayon::join(
                || pattern::run_pattern(&cfg.pattern, files, parsed_map, baseline),
                || {
                    rayon::join(
                        || {
                            rayon::join(
                                || structure::run_structure(repo_root, &cfg.structure, files),
                                || docs::run_docs(repo_root, &cfg.docs, files),
                            )
                        },
                        || plugin::run_plugins(&cfg.plugins, plugin_ctx),
                    )
                },
            )
        },
    );

    let mut raw_diags = Vec::new();
    raw_diags.extend(graph_res?);
    raw_diags.extend(size_res?);
    let pattern_out = pattern_res?;
    raw_diags.extend(pattern_out.diagnostics);
    raw_diags.extend(structure_res?);
    raw_diags.extend(docs_res?);
    raw_diags.extend(plugin_res?);
    Ok((raw_diags, pattern_out.ignores))
}

fn cmd_check(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &CheckArgs,
) -> Result<(String, i32), AppError> {
    let cfg = config::load_config(repo_root, explicit_config)?;
    let files = fs::scan_repo(repo_root, &cfg.exclude)?;
    let mut warnings = Vec::new();
    let (baseline, mode, diff_base) =
        resolve_diff_baseline(repo_root, args, &files, &mut warnings)?;

    let resolver_ctx = ResolverContext::build(repo_root, &files, &cfg.languages)?;
    let parsed_files = lang::parse_all(&files, &resolver_ctx);
    let parsed_map: HashMap<&str, &ParsedFile> = parsed_files
        .iter()
        .map(|p| (p.rel_path.as_str(), p))
        .collect();

    let mut all_edges: Vec<ImportEdge> = Vec::new();
    let mut unresolved: Vec<UnresolvedImport> = Vec::new();
    for pf in &parsed_files {
        all_edges.extend(pf.imports.iter().cloned());
        unresolved.extend(pf.unresolved_imports.iter().cloned());
    }
    unresolved.sort_by(|a, b| (&a.file, a.line, &a.specifier).cmp(&(&b.file, b.line, &b.specifier)));

    let plugin_files: Vec<String> = match &baseline {
        Some(b) => b.changed_files.iter().cloned().collect(),
        None => files.iter().map(|f| f.rel_path.clone()).collect(),
    };
    let plugin_ctx = plugin::PluginRunContext {
        repo_root,
        mode: &mode,
        diff_base: diff_base.as_deref(),
        changed_files: &plugin_files,
        trust_plugins: args.trust_plugins,
        ledger_path_override: None,
    };

    let (raw_diags, ignores) = run_check_engines(
        repo_root,
        &cfg,
        &files,
        &parsed_map,
        &all_edges,
        baseline.as_ref(),
        &plugin_ctx,
    )?;

    let (diagnostics, suppressed_count) = filter_disabled_and_suppressed(&cfg, raw_diags, &ignores);
    let exit_code = if diagnostics.iter().any(|d| d.severity == Severity::Error) {
        1
    } else {
        0
    };

    let report = CheckReport {
        schema_version: 1,
        mode,
        diff_base,
        scanned_files: files.len(),
        diagnostics,
        suppressed_count,
        unresolved_import_count: unresolved.len(),
        warnings,
        exit_code,
    };

    let rendered = output::render_check(&report, args.format, args.verbose, &unresolved);
    Ok((rendered, exit_code))
}

fn cmd_report(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &ReportArgs,
) -> Result<(String, i32), AppError> {
    let cfg = config::load_config(repo_root, explicit_config)?;
    let files = fs::scan_repo(repo_root, &cfg.exclude)?;
    let resolver_ctx = ResolverContext::build(repo_root, &files, &cfg.languages)?;
    let parsed_files = lang::parse_all(&files, &resolver_ctx);
    let parsed_map: HashMap<&str, &ParsedFile> = parsed_files
        .iter()
        .map(|p| (p.rel_path.as_str(), p))
        .collect();

    let file_paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    let file_lines: BTreeMap<String, usize> = files
        .iter()
        .filter(|f| !args.exclude_tests || !is_test_path(&f.rel_path))
        .map(|f| (f.rel_path.clone(), f.line_count))
        .collect();

    let mut rule_matches = Vec::new();
    rule_matches.extend(graph::collect_rule_matches(&cfg.graph, &file_paths));
    rule_matches.extend(size::collect_rule_matches(&cfg.size, &file_paths));
    rule_matches.extend(pattern::collect_rule_matches(&cfg.pattern, &file_paths));
    rule_matches.extend(structure::collect_rule_matches(&cfg.structure, &file_paths));
    rule_matches.extend(docs::collect_rule_matches(&cfg.docs, &file_paths));

    let (ignores, _invalid_ignore_diags) = pattern::collect_ignores(&files, &parsed_map);
    let (unresolved, all_edges, source_files, go_main_files) =
        collect_parsed_radar_data(&files, &parsed_files);
    let rust_mod_targets = lang::rust::collect_declared_mod_files(&files, &parsed_files);
    let stale_ignores =
        collect_stale_ignores(repo_root, &cfg, &files, &parsed_map, &all_edges, &ignores);
    let mut stale_overrides = size::collect_stale_overrides(&cfg.size, &files, &parsed_map);
    stale_overrides.extend(structure::collect_stale_overrides(&cfg.structure, &files));

    let excluder = fs::PathExcluder::new(&cfg.exclude)?;
    let mut git_history =
        git::load_git_history(repo_root, cfg.radar.window_days, cfg.radar.max_commits);
    for commit in &mut git_history.commits {
        commit.files.retain(|(path, _, _)| {
            !excluder.is_excluded(path) && (!args.exclude_tests || !is_test_path(path))
        });
    }

    let input = RadarInput {
        file_lines,
        rule_matches,
        ignores,
        unresolved_imports: unresolved,
        git_history,
        source_files,
        import_edges: all_edges,
        rust_mod_targets,
        go_main_files,
        stale_ignores,
        stale_overrides,
    };

    // Report mode is strictly read-only: never invokes engine::plugin and always exits 0 when config is valid
    let report = radar::run_radar(&cfg.radar, &input);
    let rendered = output::render_radar(&report, args.format, args.verbose);
    Ok((rendered, 0))
}

fn collect_parsed_radar_data(
    files: &[crate::model::FileSnapshot],
    parsed_files: &[ParsedFile],
) -> (
    Vec<UnresolvedImport>,
    Vec<ImportEdge>,
    Vec<SourceFileMeta>,
    BTreeSet<String>,
) {
    let mut unresolved = Vec::new();
    let mut all_edges = Vec::new();
    let mut source_files = Vec::new();
    let mut go_main_files = BTreeSet::new();
    let content_map: HashMap<&str, (&str, usize)> = files
        .iter()
        .map(|f| (f.rel_path.as_str(), (f.content.as_str(), f.line_count)))
        .collect();
    for pf in parsed_files {
        unresolved.extend(pf.unresolved_imports.iter().cloned());
        all_edges.extend(pf.imports.iter().cloned());
        if let Some(&(src, loc)) = content_map.get(pf.rel_path.as_str()) {
            source_files.push(SourceFileMeta {
                file: pf.rel_path.clone(),
                loc,
                language: pf.language.canonical_family().to_string(),
            });
            if pf.language == Language::Go && lang::go::is_package_main(pf.tree.root_node(), src) {
                go_main_files.insert(normalize_rel_path(&pf.rel_path));
            }
        }
    }
    (unresolved, all_edges, source_files, go_main_files)
}

fn collect_stale_ignores(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    all_edges: &[ImportEdge],
    ignores: &[IgnoreDirective],
) -> Vec<StaleIgnoreEntry> {
    if ignores.is_empty() {
        return Vec::new();
    }
    let mut raw_diags = Vec::new();
    if let Ok(d) = graph::run_graph(&cfg.graph, all_edges, None) {
        raw_diags.extend(d);
    }
    if let Ok(d) = size::run_size(&cfg.size, files, parsed_map, None) {
        raw_diags.extend(d);
    }
    if let Ok(out) = pattern::run_pattern(&cfg.pattern, files, parsed_map, None) {
        raw_diags.extend(out.diagnostics);
    }
    if let Ok(d) = structure::run_structure(repo_root, &cfg.structure, files) {
        raw_diags.extend(d);
    }
    if let Ok(d) = docs::run_docs(repo_root, &cfg.docs, files) {
        raw_diags.extend(d);
    }

    let mut stale = Vec::new();
    for ig in ignores {
        if ig.rule_id.starts_with("plugin/") || (ig.rule_id == "*" && !cfg.plugins.is_empty()) {
            continue;
        }
        if cfg.disabled.contains(&ig.rule_id) {
            stale.push(StaleIgnoreEntry {
                file: ig.file.clone(),
                line: ig.comment_line,
                rule_id: ig.rule_id.clone(),
                reason: "target rule is disabled".to_string(),
            });
            continue;
        }
        let matched = raw_diags
            .iter()
            .any(|d| !is_unsuppressible(d) && !cfg.disabled.contains(&d.rule_id) && ignore_matches_diag(ig, d));
        if !matched {
            stale.push(StaleIgnoreEntry {
                file: ig.file.clone(),
                line: ig.comment_line,
                rule_id: ig.rule_id.clone(),
                reason: "no matching diagnostic".to_string(),
            });
        }
    }
    stale
}

fn cmd_trust(repo_root: &Path, explicit_config: Option<&Path>) -> Result<(String, i32), AppError> {
    let cfg = config::load_config(repo_root, explicit_config)?;
    let fps = plugin::trust_repo_plugins(repo_root, &cfg.plugins, None)?;
    let msg = if fps.is_empty() {
        "No external plugins configured; cleared trusted plugin entries for this repository.\n"
            .to_string()
    } else {
        format!(
            "Trusted {} plugin(s) for repository ({}).\n",
            fps.len(),
            repo_root.display()
        )
    };
    Ok((msg, 0))
}

fn cmd_init(repo_root: &Path, args: &InitArgs) -> Result<(String, i32), AppError> {
    use std::io::{ErrorKind, Write};
    let target = repo_root.join("tea-guard.yaml");
    let mut replace_existing = false;
    match std::fs::symlink_metadata(&target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AppError::Config(
                    "refusing to write through symlink at tea-guard.yaml".to_string(),
                ));
            }
            if !args.force {
                return Err(AppError::Config(
                    "tea-guard.yaml already exists (pass --force to overwrite)".to_string(),
                ));
            }
            replace_existing = true;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(AppError::Io(format!(
                "failed to inspect tea-guard.yaml: {e}"
            )));
        }
    }
    let profile = if args.minimal {
        RepoInitProfile::default()
    } else {
        build_init_profile(repo_root)
    };
    let rendered = if args.minimal {
        config::render_init_template().to_string()
    } else {
        config::render_smart_init(&profile)
    };
    if replace_existing {
        let meta = std::fs::symlink_metadata(&target)
            .map_err(|e| AppError::Io(format!("failed to inspect tea-guard.yaml: {e}")))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::Config(
                "refusing to write through symlink at tea-guard.yaml".to_string(),
            ));
        }
        std::fs::remove_file(&target)
            .map_err(|e| AppError::Io(format!("failed to replace tea-guard.yaml: {e}")))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| AppError::Io(format!("failed to create tea-guard.yaml: {e}")))?;
    file.write_all(rendered.as_bytes())
        .map_err(|e| AppError::Io(format!("failed to write tea-guard.yaml: {e}")))?;
    let summary = config::format_init_summary(&profile, args.minimal);
    Ok((format!("Created {}\n{summary}", target.display()), 0))
}

fn build_init_profile(repo_root: &Path) -> RepoInitProfile {
    let Ok(files) = fs::scan_repo(repo_root, &[]) else {
        return RepoInitProfile::default();
    };
    let (languages, code_roots, has_tests) = scan_init_basics(&files);
    let (has_oversized_tsx, existing_cycles) = probe_init_parsed(repo_root, &files);
    let doc_paths = detect_doc_paths(&files);
    let broken_doc_files = probe_broken_docs(repo_root, &doc_paths, &files);

    RepoInitProfile {
        languages,
        code_roots,
        has_tests,
        has_oversized_tsx,
        doc_paths,
        broken_doc_files,
        existing_cycles,
    }
}

fn scan_init_basics(files: &[crate::model::FileSnapshot]) -> (Vec<String>, Vec<String>, bool) {
    let mut langs = BTreeSet::new();
    let mut roots = BTreeSet::new();
    let mut has_tests = false;
    for f in files {
        let rel = normalize_rel_path(&f.rel_path);
        if is_test_path(&rel) {
            has_tests = true;
            continue;
        }
        if let Some(lang) = Language::from_path(&rel) {
            langs.insert(lang.canonical_family().to_string());
            if let Some((top, _)) = rel.split_once('/') {
                if !top.starts_with('.') {
                    roots.insert(top.to_string());
                }
            }
        }
    }
    (langs.into_iter().collect(), roots.into_iter().collect(), has_tests)
}

fn probe_init_parsed(repo_root: &Path, files: &[crate::model::FileSnapshot]) -> (bool, usize) {
    let Ok(ctx) = ResolverContext::build(repo_root, files, &config::LanguagesConfig::default()) else {
        return (false, 0);
    };
    let parsed = lang::parse_all(files, &ctx);
    let mut all_edges = Vec::new();
    let mut has_oversized_tsx = false;
    for pf in &parsed {
        all_edges.extend(pf.imports.iter().cloned());
        if matches!(pf.language, Language::Tsx | Language::Jsx)
            && pf.functions.iter().any(|m| m.line_count > 80 || m.cyclomatic > 15)
        {
            has_oversized_tsx = true;
        }
    }
    let default_cfg = config::default_config();
    let existing_cycles = graph::run_graph(&default_cfg.graph, &all_edges, None)
        .map_or(0, |d| d.len());
    (has_oversized_tsx, existing_cycles)
}

fn probe_broken_docs(
    repo_root: &Path,
    doc_paths: &[String],
    files: &[crate::model::FileSnapshot],
) -> Vec<String> {
    if doc_paths.is_empty() {
        return Vec::new();
    }
    let probe_cfg = DocsConfig {
        paths: doc_paths.to_vec(),
        ..Default::default()
    };
    let mut broken = BTreeSet::new();
    if let Ok(diags) = docs::run_docs(repo_root, &probe_cfg, files) {
        for d in diags {
            broken.insert(d.file);
        }
    }
    broken.into_iter().collect()
}

fn detect_doc_paths(files: &[crate::model::FileSnapshot]) -> Vec<String> {
    let rels: BTreeSet<String> = files.iter().map(|f| normalize_rel_path(&f.rel_path)).collect();
    let mut out = Vec::new();
    for single in ["README.md", "REVIEW.md", "AGENTS.md"] {
        if rels.contains(single) {
            out.push(single.to_string());
        }
    }
    if rels
        .iter()
        .any(|p| p.starts_with("docs/") && p.ends_with(".md"))
    {
        out.push("docs/**/*.md".to_string());
    }
    if rels
        .iter()
        .any(|p| p.starts_with("skills/") && p.ends_with("/SKILL.md"))
    {
        out.push("skills/**/SKILL.md".to_string());
    }
    out
}
