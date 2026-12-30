mod frozen;
mod package_hardening;
#[cfg(test)]
mod tests;
mod workspace_deps;

pub use frozen::run_frozen_paths;
pub use package_hardening::run_package_hardening;
pub use workspace_deps::run_workspace_deps;

use crate::config::{StructureConfig, StructureDirOverride};
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, EngineKind, FileSnapshot,
    RuleMatchCount, Severity, StaleOverrideEntry,
};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub fn run_structure(
    repo_root: &Path,
    cfg: &StructureConfig,
    files: &[FileSnapshot],
) -> Result<Vec<Diagnostic>, AppError> {
    if is_empty_config(cfg) {
        return Ok(Vec::new());
    }
    let scope = compile_optional_set(&cfg.paths)?;
    let dir_scope = compile_dir_scope(&cfg.paths)?;
    let exclude = compile_set(&cfg.exclude)?;
    let mut diags = Vec::new();

    check_forbid_paths(repo_root, cfg, files, &mut diags)?;
    let (dir_files, dir_subdirs) = collect_dir_tree(files, scope.as_ref(), &exclude);
    let overrides = compile_overrides(&cfg.overrides)?;
    let forbidden_names: BTreeSet<String> = cfg
        .forbid_dir_names
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    for (dir, file_count) in &dir_files {
        if !dir_in_scope(dir, *file_count, dir_scope.as_ref(), &exclude) {
            continue;
        }
        check_single_dir(
            dir,
            *file_count,
            dir_subdirs.get(dir).map_or(0, BTreeSet::len),
            cfg,
            &forbidden_names,
            &overrides,
            &mut diags,
        );
    }

    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(cfg: &StructureConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    let exclude = compile_set(&cfg.exclude).ok();
    let mut out = Vec::new();
    for pat in &cfg.paths {
        let matched = compile_glob(pat)
            .map(|m| {
                file_paths
                    .iter()
                    .filter(|p| {
                        let norm = normalize_rel_path(p);
                        m.is_match(&norm) && !exclude.as_ref().is_some_and(|e| e.is_match(&norm))
                    })
                    .count()
            })
            .unwrap_or(0);
        out.push(RuleMatchCount {
            rule_id: "structure/paths".into(),
            engine: EngineKind::Structure,
            glob: pat.clone(),
            matched_files: matched,
        });
    }
    let dir_set = collect_all_dirs(file_paths, exclude.as_ref());
    for (idx, ov) in cfg.overrides.iter().enumerate() {
        let mut norm = normalize_rel_path(&ov.path);
        if norm.is_empty() && !ov.path.trim().is_empty() {
            norm = ".".to_string();
        }
        let matched = compile_glob(&norm)
            .map(|m| {
                dir_set
                    .iter()
                    .filter(|d| d.as_str() == norm || m.is_match(d.as_str()))
                    .count()
            })
            .unwrap_or(0);
        out.push(RuleMatchCount {
            rule_id: format!("structure/override[{idx}]"),
            engine: EngineKind::Structure,
            glob: ov.path.clone(),
            matched_files: matched,
        });
    }
    out.extend(frozen::collect_frozen_rule_matches(&cfg.frozen_paths, file_paths));
    out
}

pub fn collect_stale_overrides(
    cfg: &StructureConfig,
    files: &[FileSnapshot],
) -> Vec<StaleOverrideEntry> {
    if cfg.overrides.is_empty() {
        return Vec::new();
    }
    let Ok(scope) = compile_optional_set(&cfg.paths) else {
        return Vec::new();
    };
    let Ok(dir_scope) = compile_dir_scope(&cfg.paths) else {
        return Vec::new();
    };
    let Ok(exclude) = compile_set(&cfg.exclude) else {
        return Vec::new();
    };
    let Ok(overrides) = compile_overrides(&cfg.overrides) else {
        return Vec::new();
    };
    let (dir_files, dir_subdirs) = collect_dir_tree(files, scope.as_ref(), &exclude);
    let mut stale = Vec::new();
    for (idx, (norm, matcher, ov)) in overrides.iter().enumerate() {
        let relaxes_files = ov
            .max_files
            .zip(cfg.max_files_per_dir)
            .is_some_and(|(o, b)| o > b);
        let relaxes_subdirs = ov
            .max_subdirs
            .zip(cfg.max_subdirs_per_dir)
            .is_some_and(|(o, b)| o > b);
        let tightens_or_standalone = ov
            .max_files
            .is_some_and(|o| cfg.max_files_per_dir.is_none_or(|b| o <= b))
            || ov
                .max_subdirs
                .is_some_and(|o| cfg.max_subdirs_per_dir.is_none_or(|b| o <= b));
        if tightens_or_standalone || !(relaxes_files || relaxes_subdirs) {
            continue;
        }
        let matched_dirs: Vec<(&String, usize, usize)> = dir_files
            .iter()
            .filter(|(dir, &fc)| {
                dir_in_scope(dir, fc, dir_scope.as_ref(), &exclude)
                    && (dir.as_str() == norm || matcher.is_match(dir.as_str()))
            })
            .map(|(dir, &fc)| (dir, fc, dir_subdirs.get(dir).map_or(0, BTreeSet::len)))
            .collect();
        if matched_dirs.is_empty() {
            continue;
        }
        let needs_files = relaxes_files
            && cfg
                .max_files_per_dir
                .is_some_and(|base| matched_dirs.iter().any(|(_, fc, _)| *fc > base));
        let needs_subdirs = relaxes_subdirs
            && cfg
                .max_subdirs_per_dir
                .is_some_and(|base| matched_dirs.iter().any(|(_, _, sc)| *sc > base));
        if !needs_files && !needs_subdirs {
            stale.push(StaleOverrideEntry {
                engine: EngineKind::Structure,
                rule_id: format!("structure/override[{idx}]"),
                target: ov.path.clone(),
                reason: "all matched directories fit within base structure limits".to_string(),
            });
        }
    }
    stale
}

fn collect_all_dirs(file_paths: &[String], exclude: Option<&GlobSet>) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for p in file_paths {
        let norm = normalize_rel_path(p);
        if exclude.is_some_and(|e| e.is_match(&norm)) {
            continue;
        }
        let mut cur = norm
            .rsplit_once('/')
            .map_or_else(|| ".".to_string(), |(d, _)| d.to_string());
        dirs.insert(cur.clone());
        while cur != "." {
            cur = cur
                .rsplit_once('/')
                .map_or_else(|| ".".to_string(), |(parent, _)| parent.to_string());
            dirs.insert(cur.clone());
        }
    }
    dirs
}

fn compile_dir_scope(pats: &[String]) -> Result<Option<GlobSet>, AppError> {
    if pats.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `structure`: {e}")))?,
        );
        let norm = normalize_rel_path(pat);
        if let Some((parent, leaf)) = norm.rsplit_once('/') {
            if leaf != "**" && !parent.is_empty() {
                if let Ok(g) = GlobBuilder::new(parent).literal_separator(true).build() {
                    b.add(g);
                }
            }
        }
    }
    b.build()
        .map(Some)
        .map_err(|e| AppError::Config(format!("failed to compile `structure` globset: {e}")))
}

fn dir_in_scope(
    dir: &str,
    file_count: usize,
    dir_scope: Option<&GlobSet>,
    exclude: &GlobSet,
) -> bool {
    let probe = if dir == "." {
        "_".to_string()
    } else {
        format!("{dir}/_")
    };
    if file_count == 0 && (exclude.is_match(dir) || exclude.is_match(&probe)) {
        return false;
    }
    if file_count > 0 {
        return true;
    }
    match dir_scope {
        None => true,
        Some(s) => s.is_match(dir) || s.is_match(&probe),
    }
}

fn is_empty_config(cfg: &StructureConfig) -> bool {
    cfg.forbid_dir_names.is_empty()
        && cfg.forbid_paths.is_empty()
        && cfg.max_files_per_dir.is_none()
        && cfg.max_subdirs_per_dir.is_none()
        && cfg.max_depth.is_none()
        && cfg.overrides.is_empty()
}

fn compile_glob(pat: &str) -> Result<GlobMatcher, AppError> {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `structure`: {e}")))
}

fn compile_set(pats: &[String]) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `structure`: {e}")))?,
        );
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile `structure` globset: {e}")))
}

fn compile_optional_set(pats: &[String]) -> Result<Option<GlobSet>, AppError> {
    if pats.is_empty() {
        Ok(None)
    } else {
        Ok(Some(compile_set(pats)?))
    }
}

fn compile_overrides(
    overrides: &[StructureDirOverride],
) -> Result<Vec<(String, GlobMatcher, &StructureDirOverride)>, AppError> {
    overrides
        .iter()
        .map(|ov| {
            let mut norm = normalize_rel_path(&ov.path);
            if norm.is_empty() && !ov.path.trim().is_empty() {
                norm = ".".to_string();
            }
            Ok((norm.clone(), compile_glob(&norm)?, ov))
        })
        .collect()
}

fn is_literal_path(pat: &str) -> bool {
    !pat.contains('*') && !pat.contains('?') && !pat.contains('[') && !pat.contains('{')
}

fn check_confined_literal_exists(repo_root: &Path, raw: &str) -> Result<bool, AppError> {
    let rel = Path::new(raw);
    if raw.trim().is_empty()
        || rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(AppError::Config(format!(
            "`structure.forbid_paths` must be a repository-relative path without '..': '{raw}'"
        )));
    }
    let canon_root = std::fs::canonicalize(repo_root).map_err(|err| {
        AppError::Config(format!(
            "failed to canonicalize repo root '{}': {err}",
            repo_root.display()
        ))
    })?;
    let mut cur = repo_root.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    for (idx, comp) in comps.iter().enumerate() {
        cur.push(comp);
        let is_last = idx + 1 == comps.len();
        let meta = match std::fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => {
                return Err(AppError::Config(format!(
                    "failed to inspect `structure.forbid_paths` '{}': {err}",
                    cur.display()
                )));
            }
        };
        if !is_last {
            let canon_anc = std::fs::canonicalize(&cur).map_err(|err| {
                AppError::Config(format!(
                    "invalid ancestor symlink in `structure.forbid_paths` '{}': {err}",
                    cur.display()
                ))
            })?;
            if !canon_anc.starts_with(&canon_root) {
                return Err(AppError::Config(format!(
                    "`structure.forbid_paths` escapes repository root via symlink: '{raw}'"
                )));
            }
            if !canon_anc.is_dir() {
                return Ok(false);
            }
        } else if meta.file_type().is_symlink() {
            if let Ok(canon_leaf) = std::fs::canonicalize(&cur) {
                if !canon_leaf.starts_with(&canon_root) {
                    return Err(AppError::Config(format!(
                        "`structure.forbid_paths` leaf symlink escapes repository root: '{raw}'"
                    )));
                }
            }
            return Ok(true);
        }
    }
    Ok(true)
}

fn check_forbid_paths(
    repo_root: &Path,
    cfg: &StructureConfig,
    files: &[FileSnapshot],
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    for pat in &cfg.forbid_paths {
        if is_literal_path(pat) {
            let norm = normalize_rel_path(pat);
            if check_confined_literal_exists(repo_root, pat)? {
                diags.push(
                    Diagnostic::new(
                        "structure/forbid-path",
                        EngineKind::Structure,
                        Severity::Error,
                        &norm,
                        1,
                        format!("Forbidden retired path '{norm}' exists"),
                    )
                    .with_why("Retired god-packages or passthrough shells must stay deleted.")
                    .with_hint("Remove this path and keep logic in its target module."),
                );
            }
            continue;
        }
        let matcher = compile_glob(pat)?;
        for file in files {
            let rel = normalize_rel_path(&file.rel_path);
            if matcher.is_match(&rel) {
                diags.push(
                    Diagnostic::new(
                        "structure/forbid-path",
                        EngineKind::Structure,
                        Severity::Error,
                        &rel,
                        1,
                        format!("Path '{rel}' matches forbidden pattern '{pat}'"),
                    )
                    .with_hint("Remove or relocate this file outside the forbidden path."),
                );
            }
        }
    }
    Ok(())
}

fn collect_dir_tree(
    files: &[FileSnapshot],
    scope: Option<&GlobSet>,
    exclude: &GlobSet,
) -> (BTreeMap<String, usize>, BTreeMap<String, BTreeSet<String>>) {
    let mut dir_files: BTreeMap<String, usize> = BTreeMap::new();
    let mut dir_subdirs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for file in files {
        let rel = normalize_rel_path(&file.rel_path);
        if exclude.is_match(&rel) || scope.is_some_and(|s| !s.is_match(&rel)) {
            continue;
        }
        let dir = rel
            .rsplit_once('/')
            .map_or_else(|| ".".to_string(), |(d, _)| d.to_string());
        *dir_files.entry(dir.clone()).or_insert(0) += 1;

        let mut cur = dir;
        while cur != "." {
            let parent = cur
                .rsplit_once('/')
                .map_or_else(|| ".".to_string(), |(p, _)| p.to_string());
            dir_subdirs
                .entry(parent.clone())
                .or_default()
                .insert(cur.clone());
            dir_files.entry(parent.clone()).or_insert(0);
            cur = parent;
        }
    }
    (dir_files, dir_subdirs)
}

fn check_single_dir(
    dir: &str,
    file_count: usize,
    subdir_count: usize,
    cfg: &StructureConfig,
    forbidden_names: &BTreeSet<String>,
    overrides: &[(String, GlobMatcher, &StructureDirOverride)],
    diags: &mut Vec<Diagnostic>,
) {
    if dir != "." {
        check_dir_name_and_depth(dir, cfg.max_depth, forbidden_names, diags);
    }
    check_dir_caps(dir, file_count, subdir_count, cfg, overrides, diags);
}

fn check_dir_name_and_depth(
    dir: &str,
    max_depth: Option<usize>,
    forbidden_names: &BTreeSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let base = dir.rsplit('/').next().unwrap_or(dir).to_ascii_lowercase();
    if forbidden_names.contains(&base) {
        diags.push(
            Diagnostic::new(
                "structure/forbid-dir-name",
                EngineKind::Structure,
                Severity::Error,
                dir,
                1,
                format!("Directory '{dir}' uses forbidden vague name '{base}'"),
            )
            .with_why("Generic dumping-ground directories accumulate unrelated responsibilities.")
            .with_hint("Rename this directory after its specific domain or capability."),
        );
    }
    if let Some(limit) = max_depth {
        let depth = dir.split('/').count();
        if depth > limit {
            diags.push(
                Diagnostic::new(
                    "structure/max-depth",
                    EngineKind::Structure,
                    Severity::Error,
                    dir,
                    1,
                    format!("Directory '{dir}' has depth {depth} (limit {limit})"),
                )
                .with_fingerprint_key("dir")
                .with_hint("Flatten deeply nested directories to keep navigation predictable."),
            );
        }
    }
}

fn check_dir_caps(
    dir: &str,
    file_count: usize,
    subdir_count: usize,
    cfg: &StructureConfig,
    overrides: &[(String, GlobMatcher, &StructureDirOverride)],
    diags: &mut Vec<Diagnostic>,
) {
    let matched_ov = overrides
        .iter()
        .find(|(norm, m, _)| norm == dir || m.is_match(dir))
        .map(|(_, _, ov)| *ov);
    let max_files = matched_ov.and_then(|o| o.max_files).or(cfg.max_files_per_dir);
    let max_subdirs = matched_ov
        .and_then(|o| o.max_subdirs)
        .or(cfg.max_subdirs_per_dir);

    if let Some(limit) = max_files {
        if file_count > limit {
            diags.push(
                Diagnostic::new(
                    "structure/max-files-per-dir",
                    EngineKind::Structure,
                    Severity::Error,
                    dir,
                    1,
                    format!("Directory '{dir}' has {file_count} files (limit {limit})"),
                )
                .with_fingerprint_key("dir")
                .with_hint("Split this directory into cohesive domain subpackages."),
            );
        }
    }
    if let Some(limit) = max_subdirs {
        if subdir_count > limit {
            diags.push(
                Diagnostic::new(
                    "structure/max-subdirs",
                    EngineKind::Structure,
                    Severity::Error,
                    dir,
                    1,
                    format!("Directory '{dir}' has {subdir_count} subdirectories (limit {limit})"),
                )
                .with_fingerprint_key("dir")
                .with_hint("Group related subdirectories under cohesive parent modules."),
            );
        }
    }
}
