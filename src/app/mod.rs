mod init;
mod init_detect;

use crate::cli::{CheckArgs, Cli, Commands, ReportArgs};
use crate::config::{self, EffectiveConfig};
use crate::engine::{co_change, docs, graph, openapi, pattern, plugin, radar, size, sql, structure};
use crate::fs::{self, git};
use crate::lang::{self, ParsedFile, ResolverContext};
use crate::model::{
    ignore_matches_diag, is_test_path, normalize_rel_path, sort_diagnostics, AppError, CheckReport,
    Diagnostic, DiffBaseline, EngineKind, IgnoreDirective, ImportEdge, Language, RadarInput,
    RuleMatchCount, Severity, SourceFileMeta, StaleIgnoreEntry, UnresolvedImport,
};
use globset::GlobBuilder;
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
        Commands::Init(args) => init::cmd_init(&repo_root, &args),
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
    extra_excludes: &[String],
    warnings: &mut Vec<String>,
) -> Result<(Option<DiffBaseline>, String, Option<String>), AppError> {
    if args.all {
        return Ok((None, "all".to_string(), None));
    }
    if let Some(ref rev) = args.diff {
        let baseline = git::load_diff_baseline(repo_root, rev, files, extra_excludes)?;
        return Ok((Some(baseline), "diff".to_string(), Some(rev.clone())));
    }
    if git::is_git_repo(repo_root) && git::has_commits(repo_root) {
        let baseline = git::load_diff_baseline(repo_root, "HEAD", files, extra_excludes)?;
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
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    let changed_set = baseline.map(|b| &b.changed_files);
    let ((graph_res, size_res), (pattern_res, ((structure_res, (docs_res, (co_change_res, (openapi_res, sql_res)))), plugin_res))) = rayon::join(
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
                                || {
                                    rayon::join(
                                        || docs::run_docs(repo_root, &cfg.docs, files),
                                        || {
                                            rayon::join(
                                                || co_change::run_co_change(&cfg.co_change, files, baseline),
                                                || {
                                                    rayon::join(
                                                        || openapi::run_openapi(&cfg.openapi, files),
                                                        || sql::run_sql(&cfg.sql, files, baseline, config_file),
                                                    )
                                                },
                                            )
                                        },
                                    )
                                },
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
    raw_diags.extend(co_change_res?);
    raw_diags.extend(openapi_res?);
    raw_diags.extend(sql_res?);
    raw_diags.extend(plugin_res?);
    raw_diags.extend(check_primitive_entries(cfg, files));
    Ok((raw_diags, pattern_out.ignores))
}

fn check_primitive_entries(
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
) -> Vec<Diagnostic> {
    let config_file = cfg
        .config_path
        .as_deref()
        .unwrap_or("tea-guard.yaml");
    let mut diags = Vec::new();
    for prim in &cfg.primitives {
        let matched = GlobBuilder::new(&prim.entry)
            .literal_separator(true)
            .build()
            .ok()
            .map(|g| g.compile_matcher())
            .is_some_and(|m| files.iter().any(|f| m.is_match(&f.rel_path)));
        if !matched {
            diags.push(
                Diagnostic::new(
                    format!("meta/missing-primitive-entry/{}", prim.name),
                    EngineKind::Meta,
                    Severity::Error,
                    config_file,
                    0,
                    format!(
                        "Primitive '{}' entry '{}' matched 0 repository files",
                        prim.name, prim.entry
                    ),
                )
                .with_hint(
                    "Update `primitives[].entry` to the moved/renamed file or remove the obsolete primitive rule.",
                ),
            );
        }
    }
    diags
}

fn collect_primitive_entry_matches(
    cfg: &EffectiveConfig,
    files: &[String],
) -> Vec<RuleMatchCount> {
    cfg.primitives
        .iter()
        .map(|prim| {
            let matched_files = GlobBuilder::new(&prim.entry)
                .literal_separator(true)
                .build()
                .ok()
                .map(|g| g.compile_matcher())
                .map(|m| files.iter().filter(|f| m.is_match(f.as_str())).count())
                .unwrap_or(0);
            RuleMatchCount {
                rule_id: format!("primitive/{}", prim.name),
                engine: EngineKind::Meta,
                glob: prim.entry.clone(),
                matched_files,
            }
        })
        .collect()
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
        resolve_diff_baseline(repo_root, args, &files, &cfg.exclude, &mut warnings)?;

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
    let env_trusted = std::env::var("TEA_GUARD_TRUSTED_PLUGINS").ok();
    let explicit_trusted =
        plugin::parse_explicit_plugin_trusts(&args.trust_plugin, env_trusted.as_deref())?;
    let repo_scope_key = resolve_plugin_scope_key(repo_root);
    let plugin_ctx = plugin::PluginRunContext {
        repo_root,
        repo_scope_key: repo_scope_key.as_deref(),
        mode: &mode,
        diff_base: diff_base.as_deref(),
        changed_files: &plugin_files,
        trust_plugins: args.trust_plugins,
        explicit_trusted: &explicit_trusted,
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
    rule_matches.extend(co_change::collect_rule_matches(&cfg.co_change, &file_paths));
    rule_matches.extend(openapi::collect_rule_matches(&cfg.openapi, &file_paths));
    rule_matches.extend(sql::collect_rule_matches(&cfg.sql, &file_paths));
    rule_matches.extend(collect_primitive_entry_matches(&cfg, &file_paths));

    let (ignores, _invalid_ignore_diags) = pattern::collect_ignores(&files, &parsed_map);
    let (unresolved, all_edges, source_files, go_main_files, entrypoint_files) =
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
        entrypoint_files,
        stale_ignores,
        stale_overrides,
    };

    // Report mode is strictly read-only: never invokes engine::plugin and always exits 0 when config is valid
    let report = radar::run_radar(&cfg.radar, &cfg.graph, &input);
    let rendered = output::render_radar(&report, args.format, args.verbose);
    Ok((rendered, 0))
}

type ParsedRadarData = (
    Vec<UnresolvedImport>,
    Vec<ImportEdge>,
    Vec<SourceFileMeta>,
    BTreeSet<String>,
    BTreeSet<String>,
);

fn collect_parsed_radar_data(
    files: &[crate::model::FileSnapshot],
    parsed_files: &[ParsedFile],
) -> ParsedRadarData {
    let mut unresolved = Vec::new();
    let mut all_edges = Vec::new();
    let mut source_files = Vec::new();
    let mut go_main_files = BTreeSet::new();
    let mut entrypoint_files = BTreeSet::new();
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
            let norm = normalize_rel_path(&pf.rel_path);
            let root = pf.tree.root_node();
            match pf.language {
                Language::Go if lang::go::is_package_main(root, src) => {
                    go_main_files.insert(norm);
                }
                Language::Java if lang::java::has_main_method(root, src) => {
                    entrypoint_files.insert(norm);
                }
                Language::Kotlin if pf.functions.iter().any(|f| f.name == "main") => {
                    entrypoint_files.insert(norm);
                }
                Language::Scala
                    if pf.functions.iter().any(|f| f.name == "main")
                        || lang::jvm::scala::extends_app(src) =>
                {
                    entrypoint_files.insert(norm);
                }
                Language::Swift if lang::swift::has_main_attribute(src) => {
                    entrypoint_files.insert(norm);
                }
                Language::CSharp if lang::csharp::has_entrypoint(root, src) => {
                    entrypoint_files.insert(norm);
                }
                Language::C | Language::Cpp
                    if pf.functions.iter().any(|f| f.name == "main") =>
                {
                    entrypoint_files.insert(norm);
                }
                _ => {}
            }
        }
    }
    (unresolved, all_edges, source_files, go_main_files, entrypoint_files)
}

fn is_active_non_report_ignore(cfg: &EffectiveConfig, rule_id: &str) -> bool {
    if let Some(pid) = rule_id.strip_prefix("plugin/") {
        return cfg.plugins.iter().any(|p| p.id == pid);
    }
    if let Some(cid) = rule_id.strip_prefix("co-change/") {
        return cfg
            .co_change
            .iter()
            .any(|r| r.id == cid || r.id == rule_id);
    }
    rule_id == "*" && (!cfg.plugins.is_empty() || !cfg.co_change.is_empty())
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
    if let Ok(d) = openapi::run_openapi(&cfg.openapi, files) {
        raw_diags.extend(d);
    }
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    if let Ok(d) = sql::run_sql(&cfg.sql, files, None, config_file) {
        raw_diags.extend(d);
    }
    raw_diags.extend(check_primitive_entries(cfg, files));

    let mut stale = Vec::new();
    for ig in ignores {
        if cfg.disabled.contains(&ig.rule_id) {
            stale.push(StaleIgnoreEntry {
                file: ig.file.clone(),
                line: ig.comment_line,
                rule_id: ig.rule_id.clone(),
                reason: "target rule is disabled".to_string(),
            });
            continue;
        }
        if is_active_non_report_ignore(cfg, &ig.rule_id) {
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

fn resolve_plugin_scope_key(repo_root: &Path) -> Option<String> {
    git::resolve_git_common_dir(repo_root).and_then(|p| p.to_str().map(ToString::to_string))
}

fn cmd_trust(repo_root: &Path, explicit_config: Option<&Path>) -> Result<(String, i32), AppError> {
    let cfg = config::load_config(repo_root, explicit_config)?;
    let scope_key = resolve_plugin_scope_key(repo_root);
    let entries = plugin::trust_repo_plugins(repo_root, scope_key.as_deref(), &cfg.plugins, None)?;
    let msg = if entries.is_empty() {
        "No external plugins configured; cleared trusted plugin entries for this repository.\n"
            .to_string()
    } else {
        let mut out = format!(
            "Trusted {} plugin(s) for repository ({}):\n",
            entries.len(),
            repo_root.display()
        );
        for (id, fp) in entries {
            out.push_str(&format!("  {id}={fp}\n"));
        }
        out
    };
    Ok((msg, 0))
}

