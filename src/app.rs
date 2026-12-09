use crate::cli::{CheckArgs, Cli, Commands, InitArgs, ReportArgs};
use crate::config::{self, EffectiveConfig};
use crate::engine::{graph, pattern, plugin, radar, size, structure};
use crate::fs::{self, git};
use crate::lang::{self, ParsedFile, ResolverContext};
use crate::model::{
    sort_diagnostics, AppError, CheckReport, Diagnostic, DiffBaseline, IgnoreDirective,
    ImportEdge, RadarInput, Severity, UnresolvedImport,
};
use crate::output;
use std::collections::{BTreeMap, HashMap};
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
    ignores.iter().any(|ig| {
        if ig.file != diag.file {
            return false;
        }
        let rule_matches = ig.rule_id == diag.rule_id || ig.rule_id == "*";
        if !rule_matches {
            return false;
        }
        match ig.target_line {
            Some(line) => line == diag.line,
            None => diag.line <= 1 || diag.line == ig.comment_line + 1,
        }
    })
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
    let ((graph_res, size_res), (pattern_res, (structure_res, plugin_res))) = rayon::join(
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
                        || structure::run_structure(repo_root, &cfg.structure, files),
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

    let (ignores, _invalid_ignore_diags) = pattern::collect_ignores(&files, &parsed_map);
    let mut unresolved = Vec::new();
    for pf in &parsed_files {
        unresolved.extend(pf.unresolved_imports.iter().cloned());
    }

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
    };

    // Report mode is strictly read-only: never invokes engine::plugin and always exits 0 when config is valid
    let report = radar::run_radar(&cfg.radar, &input);
    let rendered = output::render_radar(&report, args.format, args.verbose);
    Ok((rendered, 0))
}

const TEST_FILE_SUFFIXES: &[&str] = &[
    "_test.go",
    "_test.py",
    "_test.rs",
    ".test.ts",
    ".test.tsx",
    ".test.js",
    ".test.jsx",
    ".test.mjs",
    ".spec.ts",
    ".spec.tsx",
    ".spec.js",
    ".cy.ts",
];

fn is_test_path(rel_path: &str) -> bool {
    let norm = crate::model::normalize_rel_path(rel_path);
    let fname = norm.rsplit('/').next().unwrap_or(&norm);
    if fname == "tests.rs"
        || TEST_FILE_SUFFIXES.iter().any(|s| fname.ends_with(s))
        || (fname.starts_with("test_") && fname.ends_with(".py"))
    {
        return true;
    }
    norm.split('/').any(|seg| matches!(seg, "tests" | "__tests__" | "testdata"))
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
            std::fs::remove_file(&target)
                .map_err(|e| AppError::Io(format!("failed to replace tea-guard.yaml: {e}")))?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(AppError::Io(format!(
                "failed to inspect tea-guard.yaml: {e}"
            )));
        }
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| AppError::Io(format!("failed to create tea-guard.yaml: {e}")))?;
    file.write_all(config::render_init_template().as_bytes())
        .map_err(|e| AppError::Io(format!("failed to write tea-guard.yaml: {e}")))?;
    Ok((format!("Created {}\n", target.display()), 0))
}
