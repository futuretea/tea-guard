use super::analysis::{analyze, Analysis, Mode};
use super::baseline;
use super::report_html;
use super::scope::ScopeFilter;
use crate::cli::{ReportArgs, ReportFormat};
use crate::config::{self, EffectiveConfig};
use crate::engine::{
    class, clones, co_change, docs, graph, openapi, pattern, radar, size, sql, structure, sync,
};
use crate::fs::{self, classfiles, git};
use crate::lang::ResolverContext;
use crate::model::{
    ignore_matches_diag, is_test_path, normalize_rel_path, AppError, BaselineSummary, Diagnostic,
    IgnoreDirective, ImportEdge, RadarInput, RuleMatchCount, StaleIgnoreEntry,
};
use crate::output;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(super) fn collect_all_rule_matches(
    cfg: &EffectiveConfig,
    file_paths: &[String],
) -> Vec<RuleMatchCount> {
    let mut rule_matches = Vec::new();
    rule_matches.extend(graph::collect_rule_matches(&cfg.graph, file_paths));
    rule_matches.extend(size::collect_rule_matches(&cfg.size, file_paths));
    rule_matches.extend(clones::collect_rule_matches(&cfg.clones, file_paths));
    rule_matches.extend(pattern::collect_rule_matches(&cfg.pattern, file_paths));
    rule_matches.extend(structure::collect_rule_matches(&cfg.structure, file_paths));
    rule_matches.extend(docs::collect_rule_matches(&cfg.docs, file_paths));
    rule_matches.extend(co_change::collect_rule_matches(&cfg.co_change, file_paths));
    rule_matches.extend(sync::collect_rule_matches(&cfg.sync, file_paths));
    rule_matches.extend(openapi::collect_rule_matches(&cfg.openapi, file_paths));
    rule_matches.extend(sql::collect_rule_matches(&cfg.sql, file_paths));
    rule_matches.extend(class::collect_rule_matches(&cfg.class, file_paths));
    rule_matches.extend(super::collect_primitive_entry_matches(cfg, file_paths));
    rule_matches
}

pub(super) fn cmd_report(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &ReportArgs,
) -> Result<(String, i32), AppError> {
    if args.open && args.format != ReportFormat::Html {
        return Err(AppError::Config(
            "`--open` is only supported with `--format html`".to_string(),
        ));
    }
    let scope = ScopeFilter::compile(&args.scope)?;
    let cfg = config::load_config(repo_root, explicit_config)?;
    let files = fs::scan_repo(repo_root, &cfg.exclude)?;
    let resolver_ctx = ResolverContext::build(repo_root, &files, &cfg.languages)?;
    let (mut analysis, pattern_res) = analyze(&cfg, &files, &resolver_ctx, Mode::Report(args.format));
    let mut input = build_radar_input(repo_root, &cfg, &files, &mut analysis, scope.as_ref(), args)?;
    let raw_static_diags = if !input.ignores.is_empty() || args.format == ReportFormat::Html {
        collect_static_report_diagnostics(
            repo_root, &cfg, &files, &analysis, &input.import_edges, pattern_res,
        )?
    } else {
        Vec::new()
    };
    input.stale_ignores = collect_stale_ignores(&cfg, &raw_static_diags, &input.ignores, true);

    // Report mode is strictly read-only: never invokes engine::plugin and always exits 0 when config is valid
    let report =
        radar::run_radar_with_contracts(&cfg.radar, &cfg.graph, &cfg.co_change, &cfg.sync, &input);
    let rendered = if args.format == ReportFormat::Html {
        let (active_diags, _) =
            super::filter_disabled_and_suppressed(&cfg, raw_static_diags, &input.ignores, None);
        let thermal = report_html::build_thermal_report(&report_html::ThermalBuildCtx {
            repo_root,
            cfg: &cfg,
            files: &files,
            functions: &analysis.functions,
            input: &input,
            report: &report,
            diagnostics: &active_diags,
            scope: scope.as_ref(),
            exclude_tests: args.exclude_tests,
        });
        output::render_radar_html(&thermal)
    } else {
        output::render_radar(&report, args.format, args.verbose)
    };
    let final_out =
        report_html::deliver_report_output(repo_root, rendered, args.output.as_deref(), args.open)?;
    Ok((final_out, 0))
}

fn build_radar_input(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    analysis: &mut Analysis,
    scope: Option<&ScopeFilter>,
    args: &ReportArgs,
) -> Result<RadarInput, AppError> {
    let file_paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    let file_lines: BTreeMap<String, usize> = files
        .iter()
        .filter(|f| !args.exclude_tests || !is_test_path(&f.rel_path))
        .map(|f| (f.rel_path.clone(), f.line_count))
        .collect();
    let mut file_comments = BTreeMap::new();
    let mut source_files = Vec::new();
    let mut go_main_files = BTreeSet::new();
    let mut entrypoint_files = BTreeSet::new();
    for source in analysis.report_sources.drain(..) {
        let path = &source.meta.file;
        if !args.exclude_tests || !is_test_path(path) {
            file_comments.insert(path.clone(), source.comments);
        }
        if source.entrypoint {
            if source.meta.language == "go" {
                go_main_files.insert(normalize_rel_path(path));
            } else {
                entrypoint_files.insert(normalize_rel_path(path));
            }
        }
        source_files.push(source.meta);
    }
    let (scope_files, scope_dirs) = build_scope_masks(scope, &file_paths);
    let mut extra_warnings = Vec::new();
    let baseline_summary =
        load_report_baseline_summary(repo_root, cfg, scope, &mut extra_warnings)?;
    let mut rule_matches = collect_all_rule_matches(cfg, &file_paths);
    if cfg.size.enabled && !cfg.size.asset_budgets.is_empty() {
        if let Ok(assets) =
            fs::assets::scan_asset_files(repo_root, &cfg.exclude, &cfg.size.asset_budgets, None)
        {
            let asset_paths: Vec<String> = assets.iter().map(|a| a.rel_path.clone()).collect();
            rule_matches.extend(size::collect_asset_rule_matches(&cfg.size, &asset_paths));
        }
    }
    let rust_mod_targets = analysis.rust_mod_edges.iter().map(|(_, to)| to.clone()).collect();
    let mut stale_overrides = analysis.stale_overrides(&cfg.size, files);
    stale_overrides.extend(structure::collect_stale_overrides(&cfg.structure, files));
    let git_history =
        load_filtered_git_history(repo_root, cfg, args.exclude_tests, &mut extra_warnings)?;
    let clone_groups = compute_report_clones(cfg, analysis, args.exclude_tests, scope.is_some());
    Ok(RadarInput {
        file_lines,
        rule_matches,
        ignores: std::mem::take(&mut analysis.ignores),
        unresolved_imports: std::mem::take(&mut analysis.unresolved),
        git_history,
        source_files,
        import_edges: std::mem::take(&mut analysis.imports),
        rust_mod_targets,
        go_main_files,
        entrypoint_files,
        stale_ignores: Vec::new(),
        stale_overrides,
        file_comments,
        scope_patterns: scope.map(|s| s.raw_patterns().to_vec()).unwrap_or_default(),
        scope_files,
        scope_dirs,
        extra_bucket_names: cfg.structure.forbid_dir_names.clone(),
        clone_groups,
        baseline_summary,
        extra_warnings,
    })
}

fn compute_report_clones(
    cfg: &EffectiveConfig,
    analysis: &Analysis,
    exclude_tests: bool,
    scoped: bool,
) -> Vec<crate::model::CloneGroup> {
    if cfg.radar.top_clones == 0 {
        return Vec::new();
    }
    let max_groups = if scoped {
        usize::MAX
    } else {
        cfg.radar.top_clones.saturating_mul(4).max(cfg.radar.top_clones)
    };
    let opts = clones::CloneDetectOptions {
        paths: &[],
        exclude: &cfg.clones.exclude,
        exclude_tests: exclude_tests || cfg.clones.exclude_tests,
        min_nodes: cfg.radar.clone_min_nodes,
        min_lines: cfg.radar.clone_min_lines,
        min_occurrences: 2,
        max_groups,
    };
    clones::detect_clone_groups(&analysis.clone_fragments, &opts).unwrap_or_default()
}

fn load_filtered_git_history(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    exclude_tests: bool,
    extra_warnings: &mut Vec<String>,
) -> Result<crate::model::GitHistory, AppError> {
    let excluder = fs::PathExcluder::new(&cfg.exclude)?;
    let fetch_limit = if cfg.radar.ignore_commit_patterns.is_empty() {
        cfg.radar.max_commits
    } else {
        cfg.radar.max_commits.saturating_mul(10).max(2000)
    };
    let mut git_history = git::load_git_history(repo_root, cfg.radar.window_days, fetch_limit);
    let raw_fetched = git_history.commits.len();
    git_history.commits = radar::filter_commits(&cfg.radar, &git_history.commits);
    if !cfg.radar.ignore_commit_patterns.is_empty()
        && raw_fetched >= fetch_limit
        && git_history.commits.len() < cfg.radar.max_commits
    {
        extra_warnings.push(format!(
            "radar.ignore_commit_patterns hit fetch cap ({fetch_limit} commits in {}d): kept {}/{} commits.",
            cfg.radar.window_days,
            git_history.commits.len(),
            cfg.radar.max_commits
        ));
    }
    for commit in &mut git_history.commits {
        commit.files.retain(|(path, _, _)| {
            !excluder.is_excluded(path) && (!exclude_tests || !is_test_path(path))
        });
    }
    Ok(git_history)
}

fn build_scope_masks(
    scope: Option<&ScopeFilter>,
    file_paths: &[String],
) -> (Option<BTreeSet<String>>, Option<BTreeSet<String>>) {
    let Some(sf) = scope else {
        return (None, None);
    };
    let mut files = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    for raw in file_paths {
        let norm = normalize_rel_path(raw);
        if sf.matches_file(&norm) {
            files.insert(norm.clone());
            let dir = norm
                .rsplit_once('/')
                .map_or_else(|| ".".to_string(), |(d, _)| d.to_string());
            dirs.insert(dir.clone());
            let mut cur = dir;
            while cur != "." {
                if let Some((parent, _)) = cur.rsplit_once('/') {
                    if sf.matches_dir(parent) {
                        dirs.insert(parent.to_string());
                    }
                    cur = parent.to_string();
                } else {
                    break;
                }
            }
        }
    }
    (Some(files), Some(dirs))
}

fn load_report_baseline_summary(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    scope: Option<&ScopeFilter>,
    warnings: &mut Vec<String>,
) -> Result<Option<BaselineSummary>, AppError> {
    let scope_pred = scope.map(|sf| move |p: &str| sf.matches_baseline_path(p));
    let scope_ref: Option<&dyn Fn(&str) -> bool> = scope_pred.as_ref().map(|f| f as &dyn Fn(&str) -> bool);
    match baseline::summarize_baseline_file(repo_root, &cfg.baseline, scope_ref) {
        Ok(Some(data)) => Ok(Some(BaselineSummary {
            path: data.path,
            total: data.total,
            by_rule: data.by_rule,
        })),
        Ok(None) => Ok(None),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains("escapes repository root") || msg.contains("without '..'") {
                return Err(err);
            }
            warnings.push(format!("Skipping baseline summary: {msg}"));
            Ok(None)
        }
    }
}

fn is_active_exempt_ignore(cfg: &EffectiveConfig, rule_id: &str, skip_plugins: bool) -> bool {
    if skip_plugins {
        if let Some(pid) = rule_id.strip_prefix("plugin/") {
            return cfg.plugins.iter().any(|p| p.id == pid);
        }
    }
    if let Some(cid) = rule_id.strip_prefix("co-change/") {
        return cfg
            .co_change
            .iter()
            .any(|r| r.id == cid || r.id == rule_id);
    }
    if let Some(fid) = rule_id.strip_prefix("structure/frozen-path/") {
        return cfg.structure.frozen_paths.iter().any(|r| r.name == fid);
    }
    rule_id == "*"
        && ((skip_plugins && !cfg.plugins.is_empty())
            || !cfg.co_change.is_empty()
            || !cfg.structure.frozen_paths.is_empty())
}

fn collect_static_report_diagnostics(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    analysis: &Analysis,
    all_edges: &[ImportEdge],
    pattern_res: Result<Vec<Diagnostic>, AppError>,
) -> Result<Vec<Diagnostic>, AppError> {
    let mut raw_diags = Vec::new();
    let parsed_sources: Vec<_> = analysis.functions.keys().cloned().collect();
    if let Ok(d) = graph::run_graph(&cfg.graph, all_edges, None) {
        raw_diags.extend(d);
    }
    if let Ok(d) = graph::run_unreachable(&cfg.graph, &parsed_sources, all_edges, &analysis.rust_mod_edges) {
        raw_diags.extend(d);
    }
    if let Ok(d) = analysis.run_size(&cfg.size, files, None) {
        raw_diags.extend(d);
    }
    if let Ok(d) = clones::run_clones(&cfg.clones, &analysis.clone_fragments, None) {
        raw_diags.extend(d);
    }
    if cfg.size.enabled && !cfg.size.asset_budgets.is_empty() {
        if let Ok(assets) = crate::fs::assets::scan_asset_files(
            repo_root,
            &cfg.exclude,
            &cfg.size.asset_budgets,
            None,
        ) {
            if let Ok(d) = size::run_asset_budgets(&cfg.size, &assets, false) {
                raw_diags.extend(d);
            }
        }
    }
    if let Ok(diagnostics) = pattern_res {
        raw_diags.extend(diagnostics);
    }
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    collect_static_contract_diags(repo_root, cfg, files, config_file, &mut raw_diags)?;
    raw_diags.extend(super::check_primitive_entries(cfg, files));
    Ok(raw_diags)
}

fn collect_static_contract_diags(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    config_file: &str,
    raw_diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    if let Ok(d) = structure::run_structure(repo_root, &cfg.structure, files) {
        raw_diags.extend(d);
    }
    if let Ok(d) = structure::run_workspace_deps(&cfg.structure.workspace_deps, files, config_file) {
        raw_diags.extend(d);
    }
    raw_diags.extend(structure::run_package_hardening(
        repo_root,
        &cfg.structure.package_hardening,
        files,
        config_file,
    ));
    if let Ok(d) = docs::run_docs(repo_root, &cfg.docs, files) {
        raw_diags.extend(d);
    }
    if let Ok(d) = docs::run_coverage(&cfg.docs, files, None, config_file) {
        raw_diags.extend(d);
    }
    if let Ok(d) = sync::run_sync(&cfg.sync, files, None, config_file) {
        raw_diags.extend(d);
    }
    if let Ok(d) = openapi::run_openapi(&cfg.openapi, files) {
        raw_diags.extend(d);
    }
    if let Ok(d) = sql::run_sql(&cfg.sql, files, None, config_file) {
        raw_diags.extend(d);
    }
    if cfg.class.is_active() {
        let artifacts = classfiles::scan_class_files(
            repo_root,
            &cfg.class.classes_dirs,
            cfg.class.exclude_tests,
        )?;
        let mtimes = classfiles::collect_jvm_source_mtimes(repo_root, files);
        let ctx = class::ClassRunContext {
            files,
            class_artifacts: &artifacts,
            source_mtimes: &mtimes,
            baseline: None,
            config_file,
            strict_bytecode: false,
        };
        if let Ok(out) = class::run_class(&cfg.class, &ctx) {
            raw_diags.extend(out.diagnostics);
        }
    }
    Ok(())
}

pub(super) fn collect_stale_ignores(
    cfg: &EffectiveConfig,
    raw_diags: &[Diagnostic],
    ignores: &[IgnoreDirective],
    skip_plugins: bool,
) -> Vec<StaleIgnoreEntry> {
    if ignores.is_empty() {
        return Vec::new();
    }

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
        if is_active_exempt_ignore(cfg, &ig.rule_id, skip_plugins) {
            continue;
        }
        let matched = raw_diags.iter().any(|d| {
            !super::is_unsuppressible(d)
                && !cfg.disabled.contains(&d.rule_id)
                && ignore_matches_diag(ig, d)
        });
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
