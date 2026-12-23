mod io;

pub use io::{prune_baseline_file, summarize_baseline_file, write_baseline_file};

use crate::config::{is_rule_locked, BaselineConfig, LockedConfig};
use crate::model::{
    normalize_rel_path, AppError, Diagnostic, EngineKind, FileSnapshot, Severity,
};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::Path;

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

#[derive(Clone, Copy)]
pub enum BaselineStaleMode<'a> {
    FullRepo,
    DiffRepo,
    ScopedAll(&'a dyn Fn(&str) -> bool),
    ScopedDiff(&'a dyn Fn(&str) -> bool),
    Skip,
}

pub(super) type BaselineKey = (String, String, String);

pub(super) fn entry_key(entry: &BaselineEntry) -> BaselineKey {
    (
        entry.rule_id.clone(),
        normalize_rel_path(&entry.file),
        entry.fingerprint.clone(),
    )
}

pub(super) fn diag_key(diag: &Diagnostic) -> BaselineKey {
    (
        diag.rule_id.clone(),
        normalize_rel_path(&diag.file),
        diag.fingerprint.clone(),
    )
}

fn build_existing_paths(files: &[FileSnapshot], config_file: &str) -> HashSet<String> {
    let mut paths = HashSet::new();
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

/// Apply configured external baseline to already-fingerprinted diagnostics.
#[allow(clippy::too_many_arguments)]
pub fn apply_baseline<F>(
    repo_root: &Path,
    cfg: &BaselineConfig,
    locked: &LockedConfig,
    diagnostics: Vec<Diagnostic>,
    files: &[FileSnapshot],
    config_file: &str,
    stale_mode: BaselineStaleMode<'_>,
    count_in_scope: Option<&dyn Fn(&Diagnostic) -> bool>,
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
    let baseline = io::load_baseline_file(repo_root, &norm_baseline)?;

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
                if count_in_scope.is_none_or(|f| f(&diag)) {
                    suppressed_count += 1;
                }
                continue;
            }
        }
        kept.push(diag);
    }

    collect_stale_entries(
        repo_root,
        cfg,
        &norm_baseline,
        &baseline.entries,
        &skip_stale_indices,
        &matched_indices,
        files,
        config_file,
        stale_mode,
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

fn is_entry_stale(
    repo_root: &Path,
    canon_root: Option<&Path>,
    existing_paths: Option<&HashSet<String>>,
    stale_mode: BaselineStaleMode<'_>,
    rule_id: &str,
    norm_file: &str,
) -> bool {
    match stale_mode {
        BaselineStaleMode::FullRepo | BaselineStaleMode::ScopedAll(_) => true,
        BaselineStaleMode::DiffRepo | BaselineStaleMode::ScopedDiff(_) => {
            existing_paths.is_some_and(|paths| {
                if paths.contains(norm_file) {
                    return false;
                }
                !(rule_id.starts_with("size/asset-budget/")
                    && confined_disk_entry_exists(repo_root, canon_root, norm_file))
            })
        }
        BaselineStaleMode::Skip => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_stale_entries(
    repo_root: &Path,
    cfg: &BaselineConfig,
    norm_baseline: &str,
    entries: &[BaselineEntry],
    duplicate_indices: &HashSet<usize>,
    matched_indices: &HashSet<usize>,
    files: &[FileSnapshot],
    config_file: &str,
    stale_mode: BaselineStaleMode<'_>,
    meta_diags: &mut Vec<Diagnostic>,
) {
    if matches!(stale_mode, BaselineStaleMode::Skip) {
        return;
    }
    let (existing_paths, canon_root) = match stale_mode {
        BaselineStaleMode::DiffRepo | BaselineStaleMode::ScopedDiff(_) => (
            Some(build_existing_paths(files, config_file)),
            std::fs::canonicalize(repo_root).ok(),
        ),
        _ => (None, None),
    };
    for (idx, entry) in entries.iter().enumerate() {
        if duplicate_indices.contains(&idx) || matched_indices.contains(&idx) {
            continue;
        }
        let norm_file = normalize_rel_path(&entry.file);
        if let BaselineStaleMode::ScopedAll(in_scope) | BaselineStaleMode::ScopedDiff(in_scope) = stale_mode {
            if !in_scope(&norm_file) {
                continue;
            }
        }
        if !is_entry_stale(
            repo_root,
            canon_root.as_deref(),
            existing_paths.as_ref(),
            stale_mode,
            &entry.rule_id,
            &norm_file,
        ) {
            continue;
        }
        let severity = if cfg.fail_on_stale { Severity::Error } else { Severity::Warn };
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
            "Remove this fixed entry or run `tea-guard check --prune-baseline` to prune stale baseline entries.",
        )
        .with_related_files(vec![norm_file.clone()]);
        if cfg.fail_on_stale {
            d = d.unsuppressible();
        }
        meta_diags.push(d);
    }
}

fn confined_disk_entry_exists(
    repo_root: &Path,
    canon_root: Option<&Path>,
    norm_file: &str,
) -> bool {
    let p = Path::new(norm_file);
    if norm_file.is_empty()
        || p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return false;
    }
    let candidate = repo_root.join(p);
    if std::fs::symlink_metadata(&candidate).is_err() {
        return false;
    }
    match canon_root {
        Some(root) => std::fs::canonicalize(&candidate).is_ok_and(|c| c.starts_with(root)),
        None => false,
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

#[cfg(test)]
mod tests;
