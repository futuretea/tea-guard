use crate::config::{is_rule_locked, resolve_confined_rel_path, BaselineConfig, LockedConfig};
use crate::model::{
    is_valid_fingerprint, normalize_rel_path, AppError, Diagnostic, EngineKind, FileSnapshot,
    Severity,
};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineFile {
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<BaselineEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineEntry {
    pub rule_id: String,
    pub file: String,
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

pub struct BaselineApplyOutcome {
    pub diagnostics: Vec<Diagnostic>,
    pub suppressed_count: usize,
}

fn load_baseline_file(repo_root: &Path, rel_path: &str) -> Result<BaselineFile, AppError> {
    let confined = resolve_confined_rel_path(repo_root, rel_path, "baseline file")?
        .ok_or_else(|| {
            AppError::Config(format!(
                "configured baseline file '{rel_path}' does not exist (run `tea-guard check --write-baseline` to create it)"
            ))
        })?;
    let raw = std::fs::read_to_string(&confined).map_err(|err| {
        AppError::Config(format!("failed to read baseline file '{rel_path}': {err}"))
    })?;
    parse_baseline_str(&raw, rel_path)
}

fn parse_baseline_str(raw: &str, label: &str) -> Result<BaselineFile, AppError> {
    let parsed: BaselineFile = serde_saphyr::from_str(raw).map_err(|err| {
        AppError::Config(format!("failed to parse baseline YAML '{label}': {err}"))
    })?;
    if parsed.version != 1 {
        return Err(AppError::Config(format!(
            "unsupported baseline version {} in '{label}'; expected 1",
            parsed.version
        )));
    }
    for (idx, entry) in parsed.entries.iter().enumerate() {
        validate_baseline_entry(entry, idx, label)?;
    }
    Ok(parsed)
}

fn validate_baseline_entry(entry: &BaselineEntry, idx: usize, label: &str) -> Result<(), AppError> {
    if entry.rule_id.is_empty() || entry.rule_id.chars().any(char::is_whitespace) {
        return Err(AppError::Config(format!(
            "invalid `entries[{idx}].rule_id` in baseline '{label}': must be non-empty without whitespace"
        )));
    }
    if !is_valid_fingerprint(&entry.fingerprint) {
        return Err(AppError::Config(format!(
            "invalid `entries[{idx}].fingerprint` in baseline '{label}': '{}' (expected `tg1:<24 lowercase hex>`)",
            entry.fingerprint
        )));
    }
    let file = entry.file.as_str();
    if !file.is_empty() && file != "." {
        if file != file.trim() || file.contains('\\') {
            return Err(AppError::Config(format!(
                "invalid `entries[{idx}].file` in baseline '{label}': '{file}'"
            )));
        }
        let path = Path::new(file);
        if path.is_absolute()
            || path.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(AppError::Config(format!(
                "invalid `entries[{idx}].file` in baseline '{label}': must be repository-relative without '..': '{file}'"
            )));
        }
    }
    Ok(())
}

fn build_existing_paths(files: &[FileSnapshot], config_file: &str) -> HashSet<String> {
    let mut paths = HashSet::new();
    // Repo root normalizes to "" (matches root-level `structure/*` diagnostics).
    paths.insert(String::new());
    paths.insert(normalize_rel_path(config_file));
    for f in files {
        let norm = normalize_rel_path(&f.rel_path);
        paths.insert(norm.clone());
        let mut cur = norm.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            paths.insert(parent.to_string());
            cur = parent;
        }
    }
    paths
}

type BaselineKey = (String, String, String);
type PreservedMeta = (Option<String>, Option<String>);

fn entry_key(entry: &BaselineEntry) -> BaselineKey {
    (
        entry.rule_id.clone(),
        normalize_rel_path(&entry.file),
        entry.fingerprint.clone(),
    )
}

fn diag_key(diag: &Diagnostic) -> BaselineKey {
    (
        diag.rule_id.clone(),
        normalize_rel_path(&diag.file),
        diag.fingerprint.clone(),
    )
}

/// Apply configured external baseline to already-fingerprinted diagnostics.
///
/// `can_suppress` decides whether a diagnostic is eligible for baseline suppression
/// (unsuppressible meta/plugin errors and locked-baseline rules return `false`).
#[allow(clippy::too_many_arguments)]
pub fn apply_baseline<F>(
    repo_root: &Path,
    cfg: &BaselineConfig,
    locked: &LockedConfig,
    diagnostics: Vec<Diagnostic>,
    files: &[FileSnapshot],
    config_file: &str,
    is_full_scan: bool,
    can_suppress: F,
) -> Result<BaselineApplyOutcome, AppError>
where
    F: Fn(&Diagnostic) -> bool,
{
    let Some(ref baseline_rel) = cfg.path else {
        return Ok(BaselineApplyOutcome {
            diagnostics,
            suppressed_count: 0,
        });
    };
    let norm_baseline = normalize_rel_path(baseline_rel.trim());
    let baseline = load_baseline_file(repo_root, &norm_baseline)?;

    let mut meta_diags = Vec::new();
    let (index_by_key, skip_stale_indices) =
        index_and_validate_entries(cfg, locked, &norm_baseline, &baseline.entries, &mut meta_diags);

    let mut matched_indices: HashSet<usize> = HashSet::new();
    let mut kept = Vec::with_capacity(diagnostics.len());
    let mut suppressed_count = 0usize;
    for diag in diagnostics {
        let locked_blocked = locked.forbid_baseline && is_rule_locked(locked, &diag.rule_id);
        if !locked_blocked && can_suppress(&diag) {
            if let Some(&idx) = index_by_key.get(&diag_key(&diag)) {
                matched_indices.insert(idx);
                suppressed_count += 1;
                continue;
            }
        }
        kept.push(diag);
    }

    collect_stale_entries(
        cfg,
        &norm_baseline,
        &baseline.entries,
        &skip_stale_indices,
        &matched_indices,
        files,
        config_file,
        is_full_scan,
        &mut meta_diags,
    );

    crate::model::assign_fingerprints(&mut meta_diags);
    kept.extend(meta_diags);
    Ok(BaselineApplyOutcome {
        diagnostics: kept,
        suppressed_count,
    })
}

fn index_and_validate_entries(
    cfg: &BaselineConfig,
    locked: &LockedConfig,
    norm_baseline: &str,
    entries: &[BaselineEntry],
    meta_diags: &mut Vec<Diagnostic>,
) -> (HashMap<BaselineKey, usize>, HashSet<usize>) {
    let mut index_by_key: HashMap<BaselineKey, usize> = HashMap::new();
    let mut skip_stale_indices: HashSet<usize> = HashSet::new();
    for (idx, entry) in entries.iter().enumerate() {
        validate_entry_metadata(cfg, norm_baseline, entry, meta_diags);
        if locked.forbid_baseline && is_rule_locked(locked, &entry.rule_id) {
            skip_stale_indices.insert(idx);
            meta_diags.push(
                Diagnostic::new(
                    "meta/locked-baseline",
                    EngineKind::Meta,
                    Severity::Error,
                    norm_baseline,
                    0,
                    format!(
                        "Baseline entry for locked rule '{}' on '{}' ({}) is forbidden by `locked.forbid_baseline: true`",
                        entry.rule_id,
                        normalize_rel_path(&entry.file),
                        entry.fingerprint
                    ),
                )
                .with_hint("Fix the violation and remove this entry from the baseline file.")
                .unsuppressible(),
            );
            continue;
        }
        let key = entry_key(entry);
        match index_by_key.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(idx);
            }
            Entry::Occupied(_) => {
                skip_stale_indices.insert(idx);
                meta_diags.push(
                    Diagnostic::new(
                        "meta/baseline-duplicate",
                        EngineKind::Meta,
                        Severity::Error,
                        norm_baseline,
                        0,
                        format!(
                            "Duplicate baseline entry for '{}' on '{}' ({})",
                            entry.rule_id,
                            normalize_rel_path(&entry.file),
                            entry.fingerprint
                        ),
                    )
                    .with_hint("Remove the duplicate entry from the baseline file.")
                    .unsuppressible(),
                );
            }
        }
    }
    (index_by_key, skip_stale_indices)
}

#[allow(clippy::too_many_arguments)]
fn collect_stale_entries(
    cfg: &BaselineConfig,
    norm_baseline: &str,
    entries: &[BaselineEntry],
    duplicate_indices: &HashSet<usize>,
    matched_indices: &HashSet<usize>,
    files: &[FileSnapshot],
    config_file: &str,
    is_full_scan: bool,
    meta_diags: &mut Vec<Diagnostic>,
) {
    let existing_paths = if is_full_scan {
        None
    } else {
        Some(build_existing_paths(files, config_file))
    };
    for (idx, entry) in entries.iter().enumerate() {
        if duplicate_indices.contains(&idx) || matched_indices.contains(&idx) {
            continue;
        }
        let norm_file = normalize_rel_path(&entry.file);
        let is_stale = is_full_scan
            || existing_paths
                .as_ref()
                .is_some_and(|paths| !paths.contains(&norm_file));
        if is_stale {
            let severity = if cfg.fail_on_stale {
                Severity::Error
            } else {
                Severity::Warn
            };
            let mut d = Diagnostic::new(
                "meta/baseline-stale",
                EngineKind::Meta,
                severity,
                norm_baseline,
                0,
                format!(
                    "Stale baseline entry for '{}' on '{}' ({}) matched no diagnostic",
                    entry.rule_id, norm_file, entry.fingerprint
                ),
            )
            .with_hint(
                "Remove this fixed entry or run `tea-guard check --write-baseline` to refresh the baseline.",
            );
            if cfg.fail_on_stale {
                d = d.unsuppressible();
            }
            meta_diags.push(d);
        }
    }
}

fn validate_entry_metadata(
    cfg: &BaselineConfig,
    baseline_rel: &str,
    entry: &BaselineEntry,
    out: &mut Vec<Diagnostic>,
) {
    if cfg.require_reason && entry.reason.as_deref().is_none_or(|s| s.trim().is_empty()) {
        out.push(
            Diagnostic::new(
                "meta/baseline-metadata",
                EngineKind::Meta,
                Severity::Error,
                baseline_rel,
                0,
                format!(
                    "Baseline entry for '{}' on '{}' ({}) is missing required `reason`",
                    entry.rule_id,
                    normalize_rel_path(&entry.file),
                    entry.fingerprint
                ),
            )
            .with_hint("Add a non-empty `reason` explaining why this legacy finding is baselined.")
            .unsuppressible(),
        );
    }
    if cfg.require_owner && entry.owner.as_deref().is_none_or(|s| s.trim().is_empty()) {
        out.push(
            Diagnostic::new(
                "meta/baseline-metadata",
                EngineKind::Meta,
                Severity::Error,
                baseline_rel,
                0,
                format!(
                    "Baseline entry for '{}' on '{}' ({}) is missing required `owner`",
                    entry.rule_id,
                    normalize_rel_path(&entry.file),
                    entry.fingerprint
                ),
            )
            .with_hint("Add a non-empty `owner` (team or handle) responsible for retiring this debt.")
            .unsuppressible(),
        );
    }
}

/// Resolve a confined write target inside `repo_root`, rejecting escaping symlinks on any
/// existing ancestor or target file.
fn resolve_confined_write_target(repo_root: &Path, rel: &str) -> Result<PathBuf, AppError> {
    let rel_path = Path::new(rel);
    if rel.trim().is_empty()
        || rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(AppError::Config(format!(
            "`baseline.path` must be a repository-relative path without '..': '{rel}'"
        )));
    }
    let canon_root = std::fs::canonicalize(repo_root).map_err(|err| {
        AppError::Config(format!(
            "failed to canonicalize repo root '{}': {err}",
            repo_root.display()
        ))
    })?;
    let mut cur = repo_root.to_path_buf();
    for comp in rel_path.components() {
        cur.push(comp);
        match std::fs::symlink_metadata(&cur) {
            Ok(_) => {
                let canon = std::fs::canonicalize(&cur).map_err(|err| {
                    AppError::Config(format!(
                        "invalid or dangling path component in `baseline.path` '{}': {err}",
                        cur.display()
                    ))
                })?;
                if !canon.starts_with(&canon_root) {
                    return Err(AppError::Config(format!(
                        "`baseline.path` escapes repository root via symlink: '{rel}'"
                    )));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => {
                return Err(AppError::Io(format!(
                    "failed to inspect `baseline.path` '{}': {err}",
                    cur.display()
                )));
            }
        }
    }
    Ok(repo_root.join(rel_path))
}

/// Write or refresh the configured baseline file from a full-repo diagnostic list,
/// preserving existing `reason` and `owner` annotations for matching entries.
pub fn write_baseline_file<F>(
    repo_root: &Path,
    cfg: &BaselineConfig,
    diagnostics: &[Diagnostic],
    can_baseline: F,
) -> Result<(String, usize), AppError>
where
    F: Fn(&Diagnostic) -> bool,
{
    let Some(ref raw_rel) = cfg.path else {
        return Err(AppError::Config(
            "cannot run `--write-baseline`: configure `baseline.path` in tea-guard.yaml first"
                .to_string(),
        ));
    };
    let norm_rel = normalize_rel_path(raw_rel.trim());
    let target = resolve_confined_write_target(repo_root, &norm_rel)?;

    let mut preserved: HashMap<BaselineKey, PreservedMeta> = HashMap::new();
    if let Some(existing_path) =
        resolve_confined_rel_path(repo_root, &norm_rel, "baseline file")?
    {
        let raw = std::fs::read_to_string(&existing_path).map_err(|err| {
            AppError::Config(format!(
                "failed to read existing baseline file '{norm_rel}' before updating: {err}"
            ))
        })?;
        let existing = parse_baseline_str(&raw, &norm_rel)?;
        for entry in existing.entries {
            preserved.entry(entry_key(&entry)).or_insert((entry.reason, entry.owner));
        }
    }

    let mut entries: Vec<BaselineEntry> = diagnostics
        .iter()
        .filter(|d| can_baseline(d))
        .map(|d| {
            let key = diag_key(d);
            let (reason, owner) = preserved.remove(&key).unwrap_or((None, None));
            BaselineEntry {
                rule_id: d.rule_id.clone(),
                file: normalize_rel_path(&d.file),
                fingerprint: d.fingerprint.clone(),
                message: Some(d.message.clone()),
                reason,
                owner,
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        (&a.file, &a.rule_id, &a.fingerprint).cmp(&(&b.file, &b.rule_id, &b.fingerprint))
    });
    entries.dedup_by(|a, b| a.rule_id == b.rule_id && a.file == b.file && a.fingerprint == b.fingerprint);

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            AppError::Io(format!(
                "failed to create parent directory for baseline '{}': {err}",
                target.display()
            ))
        })?;
    }

    let yaml = render_baseline_yaml(&entries);
    std::fs::write(&target, yaml).map_err(|err| {
        AppError::Io(format!(
            "failed to write baseline file '{}': {err}",
            target.display()
        ))
    })?;

    Ok((norm_rel, entries.len()))
}

fn yaml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

fn render_baseline_yaml(entries: &[BaselineEntry]) -> String {
    let mut out = String::from("# Generated by `tea-guard check --write-baseline`\nversion: 1\n");
    if entries.is_empty() {
        out.push_str("entries: []\n");
        return out;
    }
    out.push_str("entries:\n");
    for e in entries {
        let _ = writeln!(out, "  - rule_id: {}", yaml_quote(&e.rule_id));
        let _ = writeln!(out, "    file: {}", yaml_quote(&e.file));
        let _ = writeln!(out, "    fingerprint: {}", yaml_quote(&e.fingerprint));
        if let Some(ref msg) = e.message {
            let _ = writeln!(out, "    message: {}", yaml_quote(msg));
        }
        if let Some(ref reason) = e.reason {
            let _ = writeln!(out, "    reason: {}", yaml_quote(reason));
        }
        if let Some(ref owner) = e.owner {
            let _ = writeln!(out, "    owner: {}", yaml_quote(owner));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::assign_fingerprints;
    use tempfile::TempDir;

    #[test]
    fn round_trip_write_and_apply_preserves_reason_and_owner() {
        let dir = TempDir::new().unwrap();
        let cfg = BaselineConfig {
            path: Some("tea-guard-baseline.yaml".into()),
            fail_on_stale: true,
            require_reason: false,
            require_owner: false,
        };
        let mut diags = vec![Diagnostic::new(
            "openapi/missing-operation-id",
            EngineKind::OpenApi,
            Severity::Error,
            "api/openapi.json",
            10,
            "GET /users missing operationId",
        )];
        assign_fingerprints(&mut diags);

        let (rel, count) = write_baseline_file(dir.path(), &cfg, &diags, |_| true).unwrap();
        assert_eq!(rel, "tea-guard-baseline.yaml");
        assert_eq!(count, 1);

        // Manually add reason & owner, then refresh and ensure they are preserved.
        let path = dir.path().join(&rel);
        let updated = format!(
            "{}    reason: \"legacy v1\"\n    owner: \"team-api\"\n",
            std::fs::read_to_string(&path).unwrap()
        );
        std::fs::write(&path, updated).unwrap();

        let (_, count2) = write_baseline_file(dir.path(), &cfg, &diags, |_| true).unwrap();
        assert_eq!(count2, 1);
        let reread = parse_baseline_str(&std::fs::read_to_string(&path).unwrap(), &rel).unwrap();
        assert_eq!(reread.entries[0].reason.as_deref(), Some("legacy v1"));
        assert_eq!(reread.entries[0].owner.as_deref(), Some("team-api"));

        let outcome = apply_baseline(
            dir.path(),
            &cfg,
            &LockedConfig::default(),
            diags,
            &[],
            "tea-guard.yaml",
            true,
            |_| true,
        )
        .unwrap();
        assert_eq!(outcome.suppressed_count, 1);
        assert!(outcome.diagnostics.is_empty());
    }
}
