use super::{diag_key, entry_key, BaselineEntry, BaselineFile, BaselineKey};
use crate::config::{resolve_confined_rel_path, BaselineConfig};
use crate::model::{is_valid_fingerprint, normalize_rel_path, AppError, Diagnostic, Severity};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

type PreservedMeta = (Option<String>, Option<String>);

pub struct BaselinePruneOutcome {
    pub path: String,
    pub removed_count: usize,
    pub kept_count: usize,
    pub unbaselined_errors: usize,
    pub changed: bool,
}

pub struct BaselineSummaryData {
    pub path: String,
    pub total: usize,
    pub by_rule: BTreeMap<String, usize>,
}

pub(super) fn load_baseline_file(repo_root: &Path, rel_path: &str) -> Result<BaselineFile, AppError> {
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

pub(super) fn parse_baseline_str(raw: &str, label: &str) -> Result<BaselineFile, AppError> {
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

/// Strictly shrink-only baseline pruning: retains only existing entries whose `(rule_id, file, fingerprint)`
/// is still present among active eligible full-repo diagnostics (never adds new violations).
pub fn prune_baseline_file<F>(
    repo_root: &Path,
    cfg: &BaselineConfig,
    diagnostics: &[Diagnostic],
    can_baseline: F,
) -> Result<BaselinePruneOutcome, AppError>
where
    F: Fn(&Diagnostic) -> bool,
{
    let Some(ref raw_rel) = cfg.path else {
        return Err(AppError::Config(
            "cannot run `--prune-baseline`: configure `baseline.path` in tea-guard.yaml first"
                .to_string(),
        ));
    };
    let norm_rel = normalize_rel_path(raw_rel.trim());
    let existing = load_baseline_file(repo_root, &norm_rel)?;
    let target = resolve_confined_write_target(repo_root, &norm_rel)?;

    let active_keys: HashSet<BaselineKey> = diagnostics
        .iter()
        .filter(|d| can_baseline(d))
        .map(diag_key)
        .collect();

    let mut seen_keys: HashSet<BaselineKey> = HashSet::new();
    let mut kept: Vec<BaselineEntry> = Vec::new();
    for entry in &existing.entries {
        let key = entry_key(entry);
        if active_keys.contains(&key) && seen_keys.insert(key) {
            kept.push(entry.clone());
        }
    }
    kept.sort_by(|a, b| {
        (&a.file, &a.rule_id, &a.fingerprint).cmp(&(&b.file, &b.rule_id, &b.fingerprint))
    });

    let removed_count = existing.entries.len().saturating_sub(kept.len());
    let changed = kept != existing.entries;
    if changed {
        let yaml = render_baseline_yaml(&kept);
        std::fs::write(&target, yaml).map_err(|err| {
            AppError::Io(format!(
                "failed to write pruned baseline file '{}': {err}",
                target.display()
            ))
        })?;
    }

    let unbaselined_errors = diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && !(can_baseline(d) && seen_keys.contains(&diag_key(d)))
        })
        .count();

    Ok(BaselinePruneOutcome {
        path: norm_rel,
        removed_count,
        kept_count: kept.len(),
        unbaselined_errors,
        changed,
    })
}

/// Read-only summary of configured baseline entries (optionally filtered by scope) for `report`.
pub fn summarize_baseline_file(
    repo_root: &Path,
    cfg: &BaselineConfig,
    in_scope: Option<&dyn Fn(&str) -> bool>,
) -> Result<Option<BaselineSummaryData>, AppError> {
    let Some(ref raw_rel) = cfg.path else {
        return Ok(None);
    };
    let norm_rel = normalize_rel_path(raw_rel.trim());
    let Some(confined) = resolve_confined_rel_path(repo_root, &norm_rel, "baseline file")? else {
        return Err(AppError::Config(format!(
            "configured baseline file '{norm_rel}' does not exist"
        )));
    };
    let raw = std::fs::read_to_string(&confined).map_err(|err| {
        AppError::Config(format!("failed to read baseline file '{norm_rel}': {err}"))
    })?;
    let parsed = parse_baseline_str(&raw, &norm_rel)?;
    let mut by_rule: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0usize;
    for entry in &parsed.entries {
        let norm_file = normalize_rel_path(&entry.file);
        if in_scope.is_some_and(|f| !f(&norm_file)) {
            continue;
        }
        *by_rule.entry(entry.rule_id.clone()).or_insert(0) += 1;
        total += 1;
    }
    Ok(Some(BaselineSummaryData {
        path: norm_rel,
        total,
        by_rule,
    }))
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
