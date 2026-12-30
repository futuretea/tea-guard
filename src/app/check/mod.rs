mod run;

pub(crate) use run::cmd_check;

use crate::cli::{CheckArgs, FailOnLevel};
use crate::config::EffectiveConfig;
use crate::engine::pattern;
use crate::fs::{self, git};
use crate::model::{
    AppError, Diagnostic, DiffBaseline, FileSnapshot, IgnoreDirective, Severity,
};
use std::path::Path;

pub(crate) struct ResolvedCheckInputs {
    pub files: Vec<FileSnapshot>,
    pub baseline: Option<DiffBaseline>,
    pub mode: String,
    pub diff_base: Option<String>,
    pub empty_staged: bool,
}

pub(crate) fn validate_check_args(args: &CheckArgs) -> Result<(), AppError> {
    if let Some(code) = args.warning_exit_code {
        if code < 3 {
            return Err(AppError::Config(format!(
                "`--warning-exit-code` must be between 3 and 255 (codes 0, 1, 2 are reserved), got {code}"
            )));
        }
        if args.fail_on == FailOnLevel::Warn {
            return Err(AppError::Config(
                "`--warning-exit-code` cannot be combined with `--fail-on warn` (warnings already trigger exit code 1)".to_string(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn compute_check_exit_code(
    diagnostics: &[Diagnostic],
    fail_on: FailOnLevel,
    warning_exit_code: Option<u8>,
) -> i32 {
    // Unsuppressible security, governance, and strict-bytecode errors ALWAYS fail closed.
    if diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error && crate::app::is_unsuppressible(d))
    {
        return 1;
    }
    let has_error = diagnostics.iter().any(|d| d.severity == Severity::Error);
    let has_warn = diagnostics.iter().any(|d| d.severity == Severity::Warn);
    match fail_on {
        FailOnLevel::None => {
            if has_warn {
                warning_exit_code.map_or(0, i32::from)
            } else {
                0
            }
        }
        FailOnLevel::Warn => {
            if has_error || has_warn {
                1
            } else {
                0
            }
        }
        FailOnLevel::Error => {
            if has_error {
                1
            } else if has_warn {
                warning_exit_code.map_or(0, i32::from)
            } else {
                0
            }
        }
    }
}

pub(crate) fn deliver_check_output(
    rendered: String,
    output_path: Option<&Path>,
) -> Result<String, AppError> {
    let Some(path) = output_path else {
        return Ok(rendered);
    };
    if path.is_dir() {
        return Err(AppError::Config(format!(
            "`--output` path '{}' is a directory, expected a file path",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::Io(format!(
                    "failed to create parent directory for '{}': {e}",
                    path.display()
                ))
            })?;
        }
    }
    let mut payload = rendered;
    if !payload.is_empty() && !payload.ends_with('\n') {
        payload.push('\n');
    }
    std::fs::write(path, payload.as_bytes()).map_err(|e| {
        AppError::Io(format!(
            "failed to write check output to '{}': {e}",
            path.display()
        ))
    })?;
    Ok(String::new())
}

fn resolve_staged_check_inputs(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    explicit_config: Option<&Path>,
    worktree_files: &[FileSnapshot],
    warnings: &mut Vec<String>,
) -> Result<ResolvedCheckInputs, AppError> {
    let mut watch_paths = cfg.config_chain_paths.clone();
    if explicit_config.is_none() {
        for cand in ["tea-guard.yaml", ".tea-guard.yaml"] {
            if !watch_paths.iter().any(|p| p == cand) {
                watch_paths.push(cand.to_string());
            }
        }
    }
    if let Some(ref bl_path) = cfg.baseline.path {
        watch_paths.push(bl_path.clone());
    }
    git::check_staged_config_divergence(repo_root, &watch_paths)?;
    let staged = git::load_staged_snapshot(repo_root, worktree_files, &cfg.exclude)?;
    if !staged.has_staged_changes {
        warnings.push("No staged changes found in Git index.".to_string());
        return Ok(ResolvedCheckInputs {
            files: staged.files,
            baseline: Some(staged.baseline),
            mode: "staged".to_string(),
            diff_base: Some("HEAD".to_string()),
            empty_staged: true,
        });
    }
    let diff_base = Some(staged.baseline.base_ref.clone());
    Ok(ResolvedCheckInputs {
        files: staged.files,
        baseline: Some(staged.baseline),
        mode: "staged".to_string(),
        diff_base,
        empty_staged: false,
    })
}

pub(crate) fn resolve_check_inputs(
    repo_root: &Path,
    cfg: &EffectiveConfig,
    explicit_config: Option<&Path>,
    args: &CheckArgs,
    warnings: &mut Vec<String>,
) -> Result<ResolvedCheckInputs, AppError> {
    let worktree_files = fs::scan_repo(repo_root, &cfg.exclude)?;
    if args.staged {
        return resolve_staged_check_inputs(
            repo_root,
            cfg,
            explicit_config,
            &worktree_files,
            warnings,
        );
    }
    if args.all || args.write_baseline || args.prune_baseline {
        return Ok(ResolvedCheckInputs {
            files: worktree_files,
            baseline: None,
            mode: "all".to_string(),
            diff_base: None,
            empty_staged: false,
        });
    }
    if let Some(ref rev) = args.diff {
        let baseline = git::load_diff_baseline(repo_root, rev, &worktree_files, &cfg.exclude)?;
        return Ok(ResolvedCheckInputs {
            files: worktree_files,
            baseline: Some(baseline),
            mode: "diff".to_string(),
            diff_base: Some(rev.clone()),
            empty_staged: false,
        });
    }
    if git::is_git_repo(repo_root) && git::has_commits(repo_root) {
        let baseline = git::load_diff_baseline(repo_root, "HEAD", &worktree_files, &cfg.exclude)?;
        Ok(ResolvedCheckInputs {
            files: worktree_files,
            baseline: Some(baseline),
            mode: "diff".to_string(),
            diff_base: Some("HEAD".to_string()),
            empty_staged: false,
        })
    } else {
        warnings.push(
            "No Git repository with commits detected; falling back to full repository check (--all)."
                .to_string(),
        );
        Ok(ResolvedCheckInputs {
            files: worktree_files,
            baseline: None,
            mode: "all".to_string(),
            diff_base: None,
            empty_staged: false,
        })
    }
}

pub(crate) fn collect_skipped_engines(
    cfg: &EffectiveConfig,
    class_warnings: &[String],
    raw_diags: &[Diagnostic],
) -> Vec<String> {
    let mut skipped = Vec::new();
    if cfg.class.is_active()
        && (!class_warnings.is_empty()
            || raw_diags.iter().any(|d| {
                matches!(
                    d.rule_id.as_str(),
                    "class/missing-bytecode" | "class/stale-bytecode"
                )
            }))
    {
        skipped.push("class".to_string());
    }
    if raw_diags.iter().any(|d| d.rule_id == "plugin/untrusted") {
        skipped.push("plugins".to_string());
    }
    skipped
}

pub(crate) fn attach_near_miss_hints(
    cfg: &EffectiveConfig,
    diags: &mut [Diagnostic],
    ignores: &[IgnoreDirective],
) {
    if ignores.is_empty() {
        return;
    }
    for diag in diags.iter_mut() {
        if cfg.locked.forbid_inline_ignore
            && crate::config::is_rule_locked(&cfg.locked, &diag.rule_id)
        {
            continue;
        }
        if let Some(near_miss) = pattern::find_near_miss_hint(diag, ignores) {
            match &mut diag.hint {
                Some(existing) => {
                    existing.push(' ');
                    existing.push_str(&near_miss);
                }
                None => diag.hint = Some(near_miss),
            }
        }
    }
}
