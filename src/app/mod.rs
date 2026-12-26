mod baseline;
mod files_mode;
mod init;
mod init_detect;
mod report;
mod report_html;
mod rule_health;
mod scope;
mod self_test;

use crate::cli::{CheckArgs, Cli, Commands};
use crate::config::{self, EffectiveConfig, EmptyRuleAction};
use crate::engine::{class, co_change, docs, graph, openapi, pattern, plugin, size, sql, structure, sync};
use crate::fs::{self, classfiles, git};
use crate::lang::{self, ParsedFile, ResolverContext};
use crate::model::{
    assign_fingerprints, ignore_matches_diag, sort_diagnostics, AppError, CheckReport,
    ClassArtifact, Diagnostic, DiffBaseline, EngineKind, IgnoreDirective, ImportEdge,
    RuleMatchCount, Severity, UnresolvedImport,
};
use globset::GlobBuilder;
use crate::output;
use std::collections::HashMap;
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
        Commands::Report(args) => report::cmd_report(&repo_root, cli.config.as_deref(), &args),
        Commands::Trust => cmd_trust(&repo_root, cli.config.as_deref()),
        Commands::Init(args) => init::cmd_init(&repo_root, &args),
        Commands::Test(args) => self_test::cmd_test(&repo_root, cli.config.as_deref(), &args),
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
    if args.all || args.write_baseline || args.prune_baseline {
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

pub(super) fn is_unsuppressible(diag: &Diagnostic) -> bool {
    !diag.suppressible || UNSUPPRESSIBLE_RULES.contains(&diag.rule_id.as_str())
}

pub(super) fn filter_disabled_and_suppressed(
    cfg: &EffectiveConfig,
    raw: Vec<Diagnostic>,
    ignores: &[IgnoreDirective],
    count_scope: Option<&scope::ScopeFilter>,
) -> (Vec<Diagnostic>, usize) {
    let mut enabled: Vec<Diagnostic> = raw
        .into_iter()
        .filter(|d| is_unsuppressible(d) || !cfg.disabled.contains(&d.rule_id))
        .collect();
    sort_diagnostics(&mut enabled);
    assign_fingerprints(&mut enabled);

    let mut kept = Vec::new();
    let mut locked_ignore_diags = Vec::new();
    let mut seen_locked_ignores = std::collections::HashSet::new();
    let mut suppressed_count = 0usize;
    for d in enabled {
        if !is_unsuppressible(&d) {
            if let Some(ig) = ignores.iter().find(|ig| ignore_matches_diag(ig, &d)) {
                if cfg.locked.forbid_inline_ignore && config::is_rule_locked(&cfg.locked, &d.rule_id) {
                    if seen_locked_ignores.insert((ig.file.clone(), ig.comment_line, d.rule_id.clone())) {
                        locked_ignore_diags.push(
                            Diagnostic::new(
                                "meta/locked-ignore",
                                EngineKind::Meta,
                                Severity::Error,
                                &ig.file,
                                ig.comment_line,
                                format!(
                                    "Inline ignore for locked rule '{}' is forbidden by `locked.forbid_inline_ignore: true`",
                                    d.rule_id
                                ),
                            )
                            .with_hint("Remove the inline ignore directive and fix the underlying locked rule violation.")
                            .unsuppressible(),
                        );
                    }
                    kept.push(d);
                    continue;
                }
                if count_scope.is_none_or(|s| s.matches_diagnostic(&d)) {
                    suppressed_count += 1;
                }
                continue;
            }
        }
        kept.push(d);
    }
    assign_fingerprints(&mut locked_ignore_diags);
    kept.extend(locked_ignore_diags);
    (kept, suppressed_count)
}

fn is_ci_env() -> bool {
    std::env::var("CI").is_ok_and(|v| {
        let low = v.trim().to_ascii_lowercase();
        low == "true" || low == "1"
    })
}

struct CheckEnginesOutput {
    raw_diags: Vec<Diagnostic>,
    ignores: Vec<IgnoreDirective>,
    warnings: Vec<String>,
}

fn run_contract_engines(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    baseline: Option<&DiffBaseline>,
    class_ctx: &class::ClassRunContext<'_>,
    config_file: &str,
) -> Result<(Vec<Diagnostic>, Vec<String>), AppError> {
    let run_struct = || -> Result<Vec<Diagnostic>, AppError> {
        let mut d = structure::run_structure(repo_root, &cfg.structure, files)?;
        d.extend(structure::run_frozen_paths(&cfg.structure.frozen_paths, baseline)?);
        d.extend(structure::run_workspace_deps(&cfg.structure.workspace_deps, files, config_file)?);
        Ok(d)
    };
    let run_doc = || -> Result<Vec<Diagnostic>, AppError> {
        let mut d = docs::run_docs(repo_root, &cfg.docs, files)?;
        d.extend(docs::run_coverage(&cfg.docs, files, baseline, config_file)?);
        Ok(d)
    };
    let run_sync_co = || -> Result<Vec<Diagnostic>, AppError> {
        let mut d = co_change::run_co_change(&cfg.co_change, files, baseline)?;
        d.extend(sync::run_sync(&cfg.sync, files, baseline, config_file)?);
        Ok(d)
    };
    let (s_res, (d_res, (sc_res, (oa_res, (sql_res, cls_res))))) = rayon::join(run_struct, || {
        rayon::join(run_doc, || {
            rayon::join(run_sync_co, || {
                rayon::join(
                    || openapi::run_openapi(&cfg.openapi, files),
                    || rayon::join(|| sql::run_sql(&cfg.sql, files, baseline, config_file), || class::run_class(&cfg.class, class_ctx)),
                )
            })
        })
    });
    let mut diags = Vec::new();
    diags.extend(s_res?);
    diags.extend(d_res?);
    diags.extend(sc_res?);
    diags.extend(oa_res?);
    diags.extend(sql_res?);
    let class_out = cls_res?;
    diags.extend(class_out.diagnostics);
    Ok((diags, class_out.warnings))
}

pub(super) fn run_asset_budget_checks(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    base_ref: Option<&str>,
) -> Result<(Vec<Diagnostic>, Vec<String>), AppError> {
    if !cfg.size.enabled || cfg.size.asset_budgets.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let assets = fs::assets::scan_asset_files(
        repo_root, &cfg.exclude, &cfg.size.asset_budgets, base_ref,
    )?;
    let paths: Vec<String> = assets.iter().map(|a| a.rel_path.clone()).collect();
    let diags = size::run_asset_budgets(&cfg.size, &assets, base_ref.is_some())?;
    Ok((diags, paths))
}

#[allow(clippy::too_many_arguments)]
fn run_check_engines(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    all_edges: &[ImportEdge],
    parsed_files: &[ParsedFile],
    baseline: Option<&DiffBaseline>,
    plugin_ctx: &plugin::PluginRunContext<'_>,
    class_artifacts: &[ClassArtifact],
    source_mtimes: &HashMap<String, u128>,
    strict_bytecode: bool,
) -> Result<CheckEnginesOutput, AppError> {
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    let changed_set = baseline.map(|b| &b.changed_files);
    let class_ctx = class::ClassRunContext {
        files, class_artifacts, source_mtimes, baseline, config_file, strict_bytecode,
    };
    let ((graph_res, size_res), (pattern_res, (contract_res, plugin_res))) = rayon::join(
        || {
            rayon::join(
                || {
                    let mut d = graph::run_graph(&cfg.graph, all_edges, changed_set)?;
                    if !cfg.graph.no_unreachable.is_empty() {
                        let sources: Vec<_> = parsed_map.keys().map(|k| (*k).to_string()).collect();
                        let mods = lang::rust::collect_declared_mod_edges(files, parsed_files);
                        d.extend(graph::run_unreachable(&cfg.graph, &sources, all_edges, &mods)?);
                        sort_diagnostics(&mut d);
                    }
                    Ok::<Vec<Diagnostic>, AppError>(d)
                },
                || size::run_size(&cfg.size, files, parsed_map, baseline),
            )
        },
        || {
            rayon::join(
                || pattern::run_pattern(&cfg.pattern, files, parsed_map, baseline),
                || {
                    rayon::join(
                        || run_contract_engines(repo_root, cfg, files, baseline, &class_ctx, config_file),
                        || plugin::run_plugins(&cfg.plugins, plugin_ctx),
                    )
                },
            )
        },
    );

    let mut raw_diags = Vec::new();
    raw_diags.extend(graph_res?);
    raw_diags.extend(size_res?);
    let (asset_diags, asset_paths) =
        run_asset_budget_checks(repo_root, cfg, baseline.map(|b| b.base_ref.as_str()))?;
    raw_diags.extend(asset_diags);
    let pattern_out = pattern_res?;
    raw_diags.extend(pattern_out.diagnostics);
    let (contract_diags, class_warnings) = contract_res?;
    raw_diags.extend(contract_diags);
    raw_diags.extend(plugin_res?);
    raw_diags.extend(check_primitive_entries(cfg, files));
    let file_paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    raw_diags.extend(rule_health::collect_empty_rule_diagnostics(cfg, &file_paths, &asset_paths));
    Ok(CheckEnginesOutput { raw_diags, ignores: pattern_out.ignores, warnings: class_warnings })
}

pub(super) fn check_primitive_entries(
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

pub(super) fn collect_primitive_entry_matches(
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

fn collect_edges_and_unresolved(
    parsed_files: &[ParsedFile],
    scope: Option<&scope::ScopeFilter>,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let mut all_edges: Vec<ImportEdge> = Vec::new();
    let mut unresolved: Vec<UnresolvedImport> = Vec::new();
    for pf in parsed_files {
        all_edges.extend(pf.imports.iter().cloned());
        unresolved.extend(pf.unresolved_imports.iter().cloned());
    }
    if let Some(sf) = scope {
        unresolved.retain(|u| sf.matches_file(&u.file));
    }
    unresolved.sort_by(|a, b| (&a.file, a.line, &a.specifier).cmp(&(&b.file, b.line, &b.specifier)));
    (all_edges, unresolved)
}

fn try_run_baseline_action(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    args: &CheckArgs,
    after_inline: &[Diagnostic],
) -> Result<Option<(String, i32)>, AppError> {
    let can_bl = |d: &Diagnostic| {
        !(is_unsuppressible(d)
            || (cfg.locked.forbid_baseline && config::is_rule_locked(&cfg.locked, &d.rule_id)))
    };
    if args.write_baseline {
        let (path, count) = baseline::write_baseline_file(repo_root, &cfg.baseline, after_inline, can_bl)?;
        let noun = if count == 1 { "entry" } else { "entries" };
        return Ok(Some((format!("Wrote {count} baseline {noun} to {path}\n"), 0)));
    }
    if args.prune_baseline {
        let out = baseline::prune_baseline_file(repo_root, &cfg.baseline, after_inline, can_bl)?;
        let msg = if !out.changed {
            format!(
                "Baseline is already clean ({} entries in {}; {} unbaselined error(s) remain)\n",
                out.kept_count, out.path, out.unbaselined_errors
            )
        } else {
            format!(
                "Pruned {} stale baseline entry/entries ({} remaining in {}; {} unbaselined error(s) remain)\n",
                out.removed_count, out.kept_count, out.path, out.unbaselined_errors
            )
        };
        return Ok(Some((msg, 0)));
    }
    Ok(None)
}

struct ClassInputs {
    artifacts: Vec<ClassArtifact>,
    source_mtimes: HashMap<String, u128>,
    strict_bytecode: bool,
}

fn load_class_inputs(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
) -> Result<ClassInputs, AppError> {
    let (artifacts, source_mtimes) = if cfg.class.is_active() {
        (
            classfiles::scan_class_files(
                repo_root,
                &cfg.class.classes_dirs,
                cfg.class.exclude_tests,
            )?,
            classfiles::collect_jvm_source_mtimes(repo_root, files),
        )
    } else {
        (Vec::new(), HashMap::new())
    };
    let strict_bytecode = cfg.class.require_bytecode
        || is_ci_env()
        || cfg.governance.on_empty_rule == EmptyRuleAction::Error;
    Ok(ClassInputs {
        artifacts,
        source_mtimes,
        strict_bytecode,
    })
}

fn cmd_check(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &CheckArgs,
) -> Result<(String, i32), AppError> {
    if !args.files.is_empty() {
        return files_mode::cmd_check_files(repo_root, explicit_config, args);
    }
    let scope = scope::ScopeFilter::compile(&args.scope)?;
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
    let (all_edges, unresolved) = collect_edges_and_unresolved(&parsed_files, scope.as_ref());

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

    let class_inputs = load_class_inputs(repo_root, &cfg, &files)?;
    let engines_out = run_check_engines(
        repo_root, &cfg, &files, &parsed_map, &all_edges, &parsed_files,
        baseline.as_ref(), &plugin_ctx, &class_inputs.artifacts,
        &class_inputs.source_mtimes, class_inputs.strict_bytecode,
    )?;
    warnings.extend(engines_out.warnings);
    let mut raw_diags = engines_out.raw_diags;
    if mode == "all" {
        let skip_plugins = raw_diags.iter().any(|d| d.rule_id == "plugin/untrusted");
        raw_diags.extend(rule_health::collect_stale_governance_diagnostics(
            &cfg, &files, &parsed_map, &raw_diags, &engines_out.ignores, scope.as_ref(), skip_plugins,
        ));
    }
    drop(parsed_map);
    lang::drop_parsed_files(parsed_files);
    let (after_inline, inline_suppressed) =
        filter_disabled_and_suppressed(&cfg, raw_diags, &engines_out.ignores, scope.as_ref());
    if let Some(action_out) = try_run_baseline_action(repo_root, &cfg, args, &after_inline)? {
        return Ok(action_out);
    }

    let path_pred = scope.as_ref().map(|sf| move |p: &str| sf.matches_baseline_path(p));
    let stale_mode = match (mode == "all", path_pred.as_ref()) {
        (true, None) => baseline::BaselineStaleMode::FullRepo,
        (false, None) => baseline::BaselineStaleMode::DiffRepo,
        (true, Some(f)) => baseline::BaselineStaleMode::ScopedAll(f),
        (false, Some(f)) => baseline::BaselineStaleMode::ScopedDiff(f),
    };
    let report = finalize_check_report(
        repo_root, &cfg, &files, after_inline, inline_suppressed, mode, diff_base,
        scope.as_ref(), stale_mode, unresolved.len(), warnings,
    )?;
    let exit_code = report.exit_code;
    let rendered = output::render_check(&report, args.format, args.verbose, &unresolved);
    Ok((rendered, exit_code))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_check_report(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    after_inline: Vec<Diagnostic>,
    inline_suppressed: usize,
    mode: String,
    diff_base: Option<String>,
    scope: Option<&scope::ScopeFilter>,
    stale_mode: baseline::BaselineStaleMode<'_>,
    unresolved_import_count: usize,
    warnings: Vec<String>,
) -> Result<CheckReport, AppError> {
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    let diag_pred = scope.map(|sf| move |d: &Diagnostic| sf.matches_diagnostic(d));
    let diag_pred_ref: Option<&dyn Fn(&Diagnostic) -> bool> =
        diag_pred.as_ref().map(|f| f as &dyn Fn(&Diagnostic) -> bool);
    let baseline_out = baseline::apply_baseline(
        repo_root,
        &cfg.baseline,
        &cfg.locked,
        after_inline,
        files,
        config_file,
        stale_mode,
        diag_pred_ref,
        |d| !is_unsuppressible(d),
    )?;
    let mut diagnostics = baseline_out.diagnostics;
    if let Some(sf) = scope {
        diagnostics.retain(|d| sf.matches_diagnostic(d));
    }
    sort_diagnostics(&mut diagnostics);
    let baseline_suppressed_count = baseline_out.suppressed_count;
    let suppressed_count = inline_suppressed + baseline_suppressed_count;
    let exit_code = if diagnostics.iter().any(|d| d.severity == Severity::Error) { 1 } else { 0 };
    Ok(CheckReport {
        schema_version: 1,
        mode,
        diff_base,
        scope: scope.map(|s| s.raw_patterns().to_vec()).unwrap_or_default(),
        scanned_files: files.len(),
        diagnostics,
        suppressed_count,
        baseline_suppressed_count,
        unresolved_import_count,
        warnings,
        config_digest: cfg.config_digest.clone(),
        exit_code,
    })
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

