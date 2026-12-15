use crate::model::{normalize_rel_path, AppError, ClassArtifact, FileSnapshot};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const DEFAULT_MAIN_CLASS_DIRS: &[&str] = &[
    "target/classes",
    "build/classes/java/main",
    "build/classes/kotlin/main",
    "build/classes/scala/main",
];

const DEFAULT_TEST_CLASS_DIRS: &[&str] = &[
    "target/test-classes",
    "build/classes/java/test",
    "build/classes/kotlin/test",
    "build/classes/scala/test",
];

/// Scan compiled JVM `.class` files under configured (or auto-discovered Maven/Gradle) directories.
/// Every scanned directory and `.class` file is strictly confined within `canonical_repo_root`.
pub fn scan_class_files(
    repo_root: &Path,
    configured_dirs: &[String],
    exclude_tests: bool,
) -> Result<Vec<ClassArtifact>, AppError> {
    let canonical_root = repo_root.canonicalize().map_err(|e| {
        AppError::Io(format!(
            "failed to canonicalize repository root '{}': {e}",
            repo_root.display()
        ))
    })?;

    let search_dirs = resolve_search_dirs(&canonical_root, configured_dirs, exclude_tests)?;
    let mut class_paths: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_rel: BTreeSet<String> = BTreeSet::new();

    for dir in search_dirs {
        collect_class_paths_recursive(&canonical_root, &dir, &mut seen_rel, &mut class_paths)?;
    }

    let mut artifacts: Vec<ClassArtifact> = class_paths
        .into_par_iter()
        .filter_map(|(rel_path, abs_path)| {
            let bytes = std::fs::read(&abs_path).ok()?;
            let modified_ms = file_mtime_ms(&abs_path);
            Some(ClassArtifact {
                rel_path,
                bytes,
                modified_ms,
            })
        })
        .collect();

    artifacts.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(artifacts)
}

/// Collect modification timestamps (milliseconds since UNIX_EPOCH) for scanned JVM source files.
pub fn collect_jvm_source_mtimes(
    repo_root: &Path,
    files: &[FileSnapshot],
) -> HashMap<String, u128> {
    let mut out = HashMap::new();
    for f in files {
        if !(f.rel_path.ends_with(".java")
            || f.rel_path.ends_with(".kt")
            || f.rel_path.ends_with(".scala"))
        {
            continue;
        }
        let abs = repo_root.join(&f.rel_path);
        if let Some(ms) = file_mtime_ms(&abs) {
            out.insert(f.rel_path.clone(), ms);
        }
    }
    out
}

fn file_mtime_ms(path: &Path) -> Option<u128> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|d| d.as_millis())
}

fn resolve_search_dirs(
    canonical_root: &Path,
    configured_dirs: &[String],
    exclude_tests: bool,
) -> Result<Vec<PathBuf>, AppError> {
    let candidates = if !configured_dirs.is_empty() {
        configured_dirs.to_vec()
    } else {
        collect_auto_candidate_dirs(canonical_root, exclude_tests)
    };
    let mut out = Vec::new();
    for rel in &candidates {
        if let Some(dir) = confine_existing_dir(canonical_root, rel)? {
            out.push(dir);
        }
    }
    Ok(out)
}

fn collect_auto_candidate_dirs(canonical_root: &Path, exclude_tests: bool) -> Vec<String> {
    let mut candidates: Vec<String> = DEFAULT_MAIN_CLASS_DIRS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    if !exclude_tests {
        candidates.extend(DEFAULT_TEST_CLASS_DIRS.iter().map(|s| (*s).to_string()));
    }
    for sub in list_top_level_module_dirs(canonical_root) {
        for suffix in DEFAULT_MAIN_CLASS_DIRS {
            candidates.push(format!("{sub}/{suffix}"));
        }
        if !exclude_tests {
            for suffix in DEFAULT_TEST_CLASS_DIRS {
                candidates.push(format!("{sub}/{suffix}"));
            }
        }
    }
    candidates
}

fn list_top_level_module_dirs(canonical_root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(canonical_root) else {
        return Vec::new();
    };
    let mut subdirs: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if !ft.is_dir() || ft.is_symlink() {
                return None;
            }
            let name = e.file_name().to_str()?.to_string();
            let skip = name.starts_with('.')
                || matches!(name.as_str(), "target" | "build" | "node_modules");
            (!skip).then_some(name)
        })
        .collect();
    subdirs.sort();
    subdirs
}

fn confine_existing_dir(canonical_root: &Path, raw: &str) -> Result<Option<PathBuf>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Config(
            "`class.classes_dirs` entries must not be empty".to_string(),
        ));
    }
    let path_ref = Path::new(trimmed);
    if path_ref.is_absolute()
        || path_ref.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(AppError::Config(format!(
            "`class.classes_dirs` entry '{raw}' must be a repository-relative path without '..'"
        )));
    }
    let joined = canonical_root.join(path_ref);
    if !joined.exists() {
        return Ok(None);
    }
    let canon = joined.canonicalize().map_err(|e| {
        AppError::Config(format!(
            "failed to resolve `class.classes_dirs` path '{raw}': {e}"
        ))
    })?;
    if !canon.starts_with(canonical_root) {
        return Err(AppError::Config(format!(
            "`class.classes_dirs` path '{raw}' escapes repository root via symlink"
        )));
    }
    if !canon.is_dir() {
        return Ok(None);
    }
    Ok(Some(canon))
}

fn collect_class_paths_recursive(
    canonical_root: &Path,
    dir: &Path,
    seen_rel: &mut BTreeSet<String>,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), AppError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            let Ok(canon) = path.canonicalize() else {
                continue;
            };
            if !canon.starts_with(canonical_root) {
                return Err(AppError::Config(format!(
                    "symlink '{}' inside `class.classes_dirs` escapes repository root",
                    path.display()
                )));
            }
            if canon.is_dir() {
                continue; // Avoid symlink directory cycles
            }
            if canon.extension().and_then(|e| e.to_str()) == Some("class") {
                push_class_entry(canonical_root, &canon, seen_rel, out);
            }
            continue;
        }
        if meta.is_dir() {
            collect_class_paths_recursive(canonical_root, &path, seen_rel, out)?;
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("class") {
            push_class_entry(canonical_root, &path, seen_rel, out);
        }
    }
    Ok(())
}

fn push_class_entry(
    canonical_root: &Path,
    abs_path: &Path,
    seen_rel: &mut BTreeSet<String>,
    out: &mut Vec<(String, PathBuf)>,
) {
    if let Ok(rel) = abs_path.strip_prefix(canonical_root) {
        let norm = normalize_rel_path(&rel.to_string_lossy());
        if seen_rel.insert(norm.clone()) {
            out.push((norm, abs_path.to_path_buf()));
        }
    }
}
