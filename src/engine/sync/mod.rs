mod key_parity;
mod mirror;
#[cfg(test)]
mod tests;

use crate::config::SyncConfig;
use crate::model::{
    sort_diagnostics, AppError, Diagnostic, DiffBaseline, FileSnapshot, RuleMatchCount,
};

pub fn run_sync(
    cfg: &SyncConfig,
    files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
    config_file: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    if cfg.mirrors.is_empty() && cfg.key_parity.is_empty() {
        return Ok(Vec::new());
    }
    let mut diags = Vec::new();
    diags.extend(mirror::run_mirrors(&cfg.mirrors, files, baseline)?);
    diags.extend(key_parity::run_key_parity(&cfg.key_parity, files, baseline, config_file)?);
    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(cfg: &SyncConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    let mut out = mirror::collect_mirror_rule_matches(&cfg.mirrors, file_paths);
    out.extend(key_parity::collect_key_parity_rule_matches(&cfg.key_parity, file_paths));
    out
}
