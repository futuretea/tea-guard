use super::{
    collect_skipped_engines, deliver_check_output, resolve_check_inputs, validate_check_args,
};
use crate::app::analysis::{analyze, Analysis, Mode};
use crate::app::{
    baseline, check_primitive_entries, files_mode, filter_disabled_and_suppressed_opts,
    finalize_check_report, is_unsuppressible, resolve_plugin_scope_key, rule_health,
    run_asset_budget_checks, scope,
};
use crate::cli::CheckArgs;
use crate::config::{self, EffectiveConfig, EmptyRuleAction};
use crate::engine::{class, clones, co_change, docs, graph, openapi, plugin, sql, structure, sync};
use crate::fs::classfiles;
use crate::lang::ResolverContext;
use crate::model::{
    sort_diagnostics, AppError, CheckReport, ClassArtifact, Diagnostic, DiffBaseline,
};
use crate::output;
use std::collections::{HashMap, HashSet};
use std::path::Path;

struct CheckEnginesOutput {
    raw_diags: Vec<Diagnostic>,
    warnings: Vec<String>,
}

struct ClassInputs {
    artifacts: Vec<ClassArtifact>,
    source_mtimes: HashMap<String, u128>,
    strict_bytecode: bool,
}

fn is_ci_env() -> bool {
    std::env::var("CI").is_ok_and(|v| {
        let low = v.trim().to_ascii_lowercase();
        low == "true" || low == "1"
    })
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
        d.extend(structure::run_workspace_deps(
            &cfg.structure.workspace_deps,
            files,
            config_file,
        )?);
        d.extend(structure::run_package_hardening(
            repo_root,
            &cfg.structure.package_hardening,
            files,
            config_file,
        ));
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
                    || {
                        rayon::join(
                            || sql::run_sql(&cfg.sql, files, baseline, config_file),
                            || class::run_class(&cfg.class, class_ctx),
                        )
                    },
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

#[allow(clippy::too_many_arguments)]
fn run_check_engines(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    analysis: &Analysis,
    pattern_res: Result<Vec<Diagnostic>, AppError>,
    baseline: Option<&DiffBaseline>,
    staged_mode: bool,
    plugin_ctx: &plugin::PluginRunContext<'_>,
    class_inputs: &ClassInputs,
) -> Result<CheckEnginesOutput, AppError> {
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    let changed_set = baseline.map(|b| &b.changed_files);
    let class_ctx = class::ClassRunContext {
        files,
        class_artifacts: &class_inputs.artifacts,
        source_mtimes: &class_inputs.source_mtimes,
        baseline,
        config_file,
        strict_bytecode: class_inputs.strict_bytecode,
    };
    let ((graph_res, size_res), (contract_res, plugin_res)) = rayon::join(
        || {
            rayon::join(
                || {
                    let mut d = graph::run_graph(&cfg.graph, &analysis.imports, changed_set)?;
                    if !cfg.graph.no_unreachable.is_empty() {
                        let sources: Vec<_> = analysis.functions.keys().cloned().collect();
                        d.extend(graph::run_unreachable(
                            &cfg.graph,
                            &sources,
                            &analysis.imports,
                            &analysis.rust_mod_edges,
                        )?);
                        sort_diagnostics(&mut d);
                    }
                    Ok::<Vec<Diagnostic>, AppError>(d)
                },
                || analysis.run_size(&cfg.size, files, baseline),
            )
        },
        || {
            rayon::join(
                || run_contract_engines(repo_root, cfg, files, baseline, &class_ctx, config_file),
                || plugin::run_plugins(&cfg.plugins, plugin_ctx),
            )
        },
    );

    let mut raw_diags = Vec::new();
    raw_diags.extend(graph_res?);
    raw_diags.extend(size_res?);
    raw_diags.extend(clones::run_clones(
        &cfg.clones,
        &analysis.clone_fragments,
        baseline,
    )?);
    let (asset_diags, asset_paths) = run_asset_budget_checks(
        repo_root,
        cfg,
        baseline.map(|b| b.base_ref.as_str()),
        staged_mode,
    )?;
    raw_diags.extend(asset_diags);
    raw_diags.extend(pattern_res?);
    let (contract_diags, class_warnings) = contract_res?;
    raw_diags.extend(contract_diags);
    raw_diags.extend(plugin_res?);
    raw_diags.extend(check_primitive_entries(cfg, files));
    let file_paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    raw_diags.extend(rule_health::collect_empty_rule_diagnostics(
        cfg,
        &file_paths,
        &asset_paths,
    ));
    Ok(CheckEnginesOutput {
        raw_diags,
        warnings: class_warnings,
    })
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
        let (path, count) =
            baseline::write_baseline_file(repo_root, &cfg.baseline, after_inline, can_bl)?;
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

fn render_empty_staged(
    cfg: &EffectiveConfig,
    args: &CheckArgs,
    scope: Option<&scope::ScopeFilter>,
    diff_base: Option<String>,
    warnings: Vec<String>,
) -> Result<(String, i32), AppError> {
    let report = CheckReport {
        schema_version: 1,
        mode: "staged".to_string(),
        diff_base,
        scope: scope.map(|s| s.raw_patterns().to_vec()).unwrap_or_default(),
        scanned_files: 0,
        complete: true,
        skipped_engines: Vec::new(),
        diagnostics: Vec::new(),
        suppressed_count: 0,
        baseline_suppressed_count: 0,
        unresolved_import_count: 0,
        warnings,
        config_digest: cfg.config_digest.clone(),
        exit_code: 0,
    };
    let rendered = output::render_check(&report, args.format, args.verbose, &[]);
    Ok((deliver_check_output(rendered, args.output.as_deref())?, 0))
}

struct PluginRunInputs {
    files: Vec<String>,
    explicit_trusted: HashMap<String, HashSet<String>>,
    repo_scope_key: Option<String>,
}

fn build_plugin_run_inputs(
    repo_root: &Path,
    args: &CheckArgs,
    files: &[crate::model::FileSnapshot],
    baseline: Option<&DiffBaseline>,
) -> Result<PluginRunInputs, AppError> {
    let plugin_files: Vec<String> = match baseline {
        Some(b) => b.changed_files.iter().cloned().collect(),
        None => files.iter().map(|f| f.rel_path.clone()).collect(),
    };
    let env_trusted = std::env::var("TEA_GUARD_TRUSTED_PLUGINS").ok();
    let explicit_trusted =
        plugin::parse_explicit_plugin_trusts(&args.trust_plugin, env_trusted.as_deref())?;
    let repo_scope_key = resolve_plugin_scope_key(repo_root);
    Ok(PluginRunInputs {
        files: plugin_files,
        explicit_trusted,
        repo_scope_key,
    })
}

fn prepare_unresolved_and_stale_mode<'a>(
    unresolved: &mut Vec<crate::model::UnresolvedImport>,
    mode: &str,
    scope: Option<&'a scope::ScopeFilter>,
) -> (Option<impl Fn(&str) -> bool + 'a>, bool) {
    if let Some(sf) = scope {
        unresolved.retain(|u| sf.matches_file(&u.file));
    }
    unresolved
        .sort_by(|a, b| (&a.file, a.line, &a.specifier).cmp(&(&b.file, b.line, &b.specifier)));
    let path_pred = scope.map(|sf| move |p: &str| sf.matches_baseline_path(p));
    (path_pred, mode == "all")
}

pub(crate) fn cmd_check(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &CheckArgs,
) -> Result<(String, i32), AppError> {
    validate_check_args(args)?;
    if !args.files.is_empty() {
        return files_mode::cmd_check_files(repo_root, explicit_config, args);
    }
    let scope = scope::ScopeFilter::compile(&args.scope)?;
    let cfg = config::load_config(repo_root, explicit_config)?;
    let mut warnings = Vec::new();
    if args.no_inline_ignores {
        warnings.push(
            "Audit mode (`--no-inline-ignores`): inline ignore suppressions are bypassed in memory."
                .to_string(),
        );
    }
    let resolved = resolve_check_inputs(repo_root, &cfg, explicit_config, args, &mut warnings)?;
    if resolved.empty_staged {
        return render_empty_staged(&cfg, args, scope.as_ref(), resolved.diff_base, warnings);
    }
    let (files, baseline, mode, diff_base) =
        (resolved.files, resolved.baseline, resolved.mode, resolved.diff_base);

    let resolver_ctx = ResolverContext::build(repo_root, &files, &cfg.languages)?;
    let (mut analysis, pattern_res) =
        analyze(&cfg, &files, &resolver_ctx, Mode::Check(baseline.as_ref()));
    let plugin_inputs = build_plugin_run_inputs(repo_root, args, &files, baseline.as_ref())?;
    let plugin_ctx = plugin::PluginRunContext {
        repo_root,
        repo_scope_key: plugin_inputs.repo_scope_key.as_deref(),
        mode: &mode,
        diff_base: diff_base.as_deref(),
        changed_files: &plugin_inputs.files,
        trust_plugins: args.trust_plugins,
        explicit_trusted: &plugin_inputs.explicit_trusted,
        ledger_path_override: None,
    };

    let class_inputs = load_class_inputs(repo_root, &cfg, &files)?;
    let engines_out = run_check_engines(
        repo_root, &cfg, &files, &analysis, pattern_res, baseline.as_ref(), mode == "staged",
        &plugin_ctx, &class_inputs,
    )?;
    let skipped_engines =
        collect_skipped_engines(&cfg, &engines_out.warnings, &engines_out.raw_diags);
    warnings.extend(engines_out.warnings);
    let mut raw_diags = engines_out.raw_diags;
    if mode == "all" {
        let skip_plugins = raw_diags.iter().any(|d| d.rule_id == "plugin/untrusted");
        raw_diags.extend(rule_health::collect_stale_governance_diagnostics(
            &cfg, &files, &analysis, &raw_diags, scope.as_ref(), skip_plugins,
        ));
    }
    let (after_inline, inline_suppressed) = filter_disabled_and_suppressed_opts(
        &cfg, raw_diags, &analysis.ignores, scope.as_ref(), args.no_inline_ignores,
    );
    if let Some(action_out) = try_run_baseline_action(repo_root, &cfg, args, &after_inline)? {
        return Ok(action_out);
    }

    let (path_pred, is_all) =
        prepare_unresolved_and_stale_mode(&mut analysis.unresolved, &mode, scope.as_ref());
    let stale_mode = match (is_all, path_pred.as_ref()) {
        (true, None) => baseline::BaselineStaleMode::FullRepo,
        (false, None) => baseline::BaselineStaleMode::DiffRepo,
        (true, Some(f)) => baseline::BaselineStaleMode::ScopedAll(f),
        (false, Some(f)) => baseline::BaselineStaleMode::ScopedDiff(f),
    };
    let report = finalize_check_report(
        repo_root, &cfg, &files, after_inline, inline_suppressed, mode, diff_base,
        scope.as_ref(), stale_mode, analysis.unresolved.len(), warnings, skipped_engines,
        args.fail_on, args.warning_exit_code,
    )?;
    let exit_code = report.exit_code;
    let rendered = output::render_check(&report, args.format, args.verbose, &analysis.unresolved);
    Ok((deliver_check_output(rendered, args.output.as_deref())?, exit_code))
}
