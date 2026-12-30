mod analysis;
mod baseline;
mod check;
mod files_mode;
mod init;
mod init_detect;
mod report;
mod report_html;
mod rule_health;
mod rules;
mod scope;
mod self_test;

use crate::cli::{CheckOutputFormat, Cli, Commands, FailOnLevel, OutputFormat, ReportFormat};
use crate::config::{self, EffectiveConfig};
use crate::engine::{plugin, size};
use crate::fs::{self, git};
use crate::model::{
    assign_fingerprints, ignore_matches_diag, sort_diagnostics, AppError, CheckReport, Diagnostic,
    EngineKind, IgnoreDirective, RuleMatchCount, Severity,
};
use crate::output;
use globset::GlobBuilder;
use std::path::{Path, PathBuf};

const UNSUPPRESSIBLE_RULES: &[&str] = &["plugin/untrusted", "meta/invalid-ignore"];

pub fn run_cli(cli: Cli) -> i32 {
    let json_err_target = extract_json_error_target(&cli.command);
    let repo_root = match resolve_repo_root(cli.root.as_deref()) {
        Ok(p) => p,
        Err(e) => return handle_cli_error(&e, json_err_target.as_ref()),
    };

    let result = match cli.command {
        Commands::Check(args) => check::cmd_check(&repo_root, cli.config.as_deref(), &args),
        Commands::Report(args) => report::cmd_report(&repo_root, cli.config.as_deref(), &args),
        Commands::Trust => cmd_trust(&repo_root, cli.config.as_deref()),
        Commands::Init(args) => init::cmd_init(&repo_root, &args),
        Commands::Test(args) => self_test::cmd_test(&repo_root, cli.config.as_deref(), &args),
        Commands::Rules(args) => rules::cmd_rules(&repo_root, cli.config.as_deref(), &args),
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
        Err(err) => handle_cli_error(&err, json_err_target.as_ref()),
    }
}

struct JsonErrorTarget {
    output_file: Option<PathBuf>,
}

fn extract_json_error_target(cmd: &Commands) -> Option<JsonErrorTarget> {
    match cmd {
        Commands::Check(args) if args.format == CheckOutputFormat::Json => Some(JsonErrorTarget {
            output_file: args.output.clone(),
        }),
        Commands::Report(args) if args.format == ReportFormat::Json => Some(JsonErrorTarget {
            output_file: args.output.clone(),
        }),
        Commands::Test(args) if args.format == OutputFormat::Json => {
            Some(JsonErrorTarget { output_file: None })
        }
        Commands::Rules(args) if args.format == OutputFormat::Json => {
            Some(JsonErrorTarget { output_file: None })
        }
        _ => None,
    }
}

fn handle_cli_error(err: &AppError, json_target: Option<&JsonErrorTarget>) -> i32 {
    eprintln!("{err}");
    if let Some(target) = json_target {
        let payload = output::render_json_error(err);
        let written = target
            .output_file
            .as_deref()
            .is_some_and(|path| check::deliver_check_output(payload.clone(), Some(path)).is_ok());
        if !written {
            println!("{payload}");
        }
    }
    2
}

fn resolve_repo_root(explicit: Option<&Path>) -> Result<PathBuf, AppError> {
    match explicit {
        Some(p) => Ok(p.to_path_buf()),
        None => std::env::current_dir()
            .map_err(|e| AppError::Io(format!("failed to read current directory: {e}"))),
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
    filter_disabled_and_suppressed_opts(cfg, raw, ignores, count_scope, false)
}

pub(super) fn filter_disabled_and_suppressed_opts(
    cfg: &EffectiveConfig,
    raw: Vec<Diagnostic>,
    ignores: &[IgnoreDirective],
    count_scope: Option<&scope::ScopeFilter>,
    no_inline_ignores: bool,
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
                if !no_inline_ignores {
                    if count_scope.is_none_or(|s| s.matches_diagnostic(&d)) {
                        suppressed_count += 1;
                    }
                    continue;
                }
            }
        }
        kept.push(d);
    }
    if !no_inline_ignores {
        check::attach_near_miss_hints(cfg, &mut kept, ignores);
    }
    assign_fingerprints(&mut locked_ignore_diags);
    kept.extend(locked_ignore_diags);
    (kept, suppressed_count)
}

pub(super) fn run_asset_budget_checks(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    base_ref: Option<&str>,
    staged_mode: bool,
) -> Result<(Vec<Diagnostic>, Vec<String>), AppError> {
    if !cfg.size.enabled || cfg.size.asset_budgets.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let assets = if staged_mode {
        fs::assets::scan_staged_asset_files(repo_root, &cfg.exclude, &cfg.size.asset_budgets)?
    } else {
        fs::assets::scan_asset_files(repo_root, &cfg.exclude, &cfg.size.asset_budgets, base_ref)?
    };
    let paths: Vec<String> = assets.iter().map(|a| a.rel_path.clone()).collect();
    let diags = size::run_asset_budgets(&cfg.size, &assets, staged_mode || base_ref.is_some())?;
    Ok((diags, paths))
}

pub(super) fn check_primitive_entries(
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
) -> Vec<Diagnostic> {
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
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
    skipped_engines: Vec<String>,
    fail_on: FailOnLevel,
    warning_exit_code: Option<u8>,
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
    let exit_code = check::compute_check_exit_code(&diagnostics, fail_on, warning_exit_code);
    let complete = skipped_engines.is_empty();
    Ok(CheckReport {
        schema_version: 1,
        mode,
        diff_base,
        scope: scope.map(|s| s.raw_patterns().to_vec()).unwrap_or_default(),
        scanned_files: files.len(),
        complete,
        skipped_engines,
        diagnostics,
        suppressed_count,
        baseline_suppressed_count,
        unresolved_import_count,
        warnings,
        config_digest: cfg.config_digest.clone(),
        exit_code,
    })
}

pub(super) fn resolve_plugin_scope_key(repo_root: &Path) -> Option<String> {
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
