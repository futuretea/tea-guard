use super::{git, PathExcluder, BUILTIN_EXCLUDED_DIRS};
use crate::config::AssetBudgetRule;
use crate::model::{normalize_rel_path, AppError, AssetFileMeta};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Scan repository file metadata (size in bytes only; never reads file contents) for binary/asset
/// budget checks. When `diff_base_ref` is `Some`, also marks added/modified/type-changed files and
/// loads base blob byte sizes for modified matching budget targets via deadlock-free batched
/// `git cat-file --batch-check`.
pub fn scan_asset_files(
    repo_root: &Path,
    extra_excludes: &[String],
    budgets: &[AssetBudgetRule],
    diff_base_ref: Option<&str>,
) -> Result<Vec<AssetFileMeta>, AppError> {
    let excluder = PathExcluder::new(extra_excludes)?;
    let disk_sizes = walk_disk_sizes(repo_root, &excluder);
    attach_diff_sizes(repo_root, disk_sizes, budgets, diff_base_ref)
}

/// Scan asset byte sizes directly from the Git index (`--staged` mode), avoiding unborn-HEAD
/// errors and ensuring unstaged working-tree asset edits do not leak into staged checks.
pub fn scan_staged_asset_files(
    repo_root: &Path,
    extra_excludes: &[String],
    budgets: &[AssetBudgetRule],
) -> Result<Vec<AssetFileMeta>, AppError> {
    let excluder = PathExcluder::new(extra_excludes)?;
    let prefix = git::resolve_git_prefix(repo_root);
    let commits_exist = git::has_commits(repo_root);
    let base_tree = if commits_exist { "HEAD" } else { git::EMPTY_TREE_SHA };
    let (added, modified) = collect_staged_changed_asset_paths(repo_root, base_tree, &prefix)?;
    let index_paths = list_staged_index_paths(repo_root, &prefix, &excluder)?;
    let budget_matcher = compile_budget_union(budgets);
    let relevant: Vec<String> = index_paths
        .iter()
        .filter(|rel| budget_matcher.is_match(rel))
        .cloned()
        .collect();
    let index_sizes = load_spec_blob_sizes(repo_root, ":0", &prefix, &relevant);
    let mod_list: Vec<String> = relevant
        .iter()
        .filter(|rel| modified.contains(*rel))
        .cloned()
        .collect();
    let base_sizes = if commits_exist {
        load_spec_blob_sizes(repo_root, "HEAD", &prefix, &mod_list)
    } else {
        HashMap::new()
    };

    Ok(index_paths
        .into_iter()
        .map(|rel_path| {
            let is_added = added.contains(&rel_path);
            let is_mod = modified.contains(&rel_path);
            let bytes = index_sizes.get(&rel_path).copied().unwrap_or(0);
            AssetFileMeta {
                base_bytes: if is_mod { base_sizes.get(&rel_path).copied() } else { None },
                changed_in_diff: is_added || is_mod,
                rel_path,
                bytes,
            }
        })
        .collect())
}

/// Load asset metadata for an explicit set of repo-relative target paths (used by `--files` mode).
pub fn scan_target_asset_files(
    repo_root: &Path,
    target_rels: &[String],
    budgets: &[AssetBudgetRule],
    diff_base_ref: Option<&str>,
) -> Result<Vec<AssetFileMeta>, AppError> {
    let mut disk_sizes: Vec<(String, u64)> = target_rels
        .iter()
        .filter_map(|rel| {
            let norm = normalize_rel_path(rel);
            let meta = std::fs::metadata(repo_root.join(&norm)).ok()?;
            meta.is_file().then_some((norm, meta.len()))
        })
        .collect();
    disk_sizes.sort_by(|a, b| a.0.cmp(&b.0));
    disk_sizes.dedup_by(|a, b| a.0 == b.0);
    attach_diff_sizes(repo_root, disk_sizes, budgets, diff_base_ref)
}

fn walk_disk_sizes(repo_root: &Path, excluder: &PathExcluder) -> Vec<(String, u64)> {
    let mut walker = WalkBuilder::new(repo_root);
    walker
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !(entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false)
                && BUILTIN_EXCLUDED_DIRS.contains(&name.as_ref()))
        });

    let mut disk_sizes: Vec<(String, u64)> = Vec::new();
    for entry_res in walker.build() {
        let Ok(entry) = entry_res else { continue };
        if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
            continue;
        }
        let Ok(rel_raw) = entry.path().strip_prefix(repo_root) else { continue };
        let rel = normalize_rel_path(&rel_raw.to_string_lossy());
        if excluder.is_excluded(&rel) {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            disk_sizes.push((rel, meta.len()));
        }
    }
    disk_sizes.sort_by(|a, b| a.0.cmp(&b.0));
    disk_sizes
}

fn attach_diff_sizes(
    repo_root: &Path,
    disk_sizes: Vec<(String, u64)>,
    budgets: &[AssetBudgetRule],
    diff_base_ref: Option<&str>,
) -> Result<Vec<AssetFileMeta>, AppError> {
    let Some(base_ref) = diff_base_ref else {
        return Ok(disk_sizes
            .into_iter()
            .map(|(rel_path, bytes)| AssetFileMeta {
                rel_path,
                bytes,
                base_bytes: None,
                changed_in_diff: true,
            })
            .collect());
    };

    let (resolved_sha, _) = git::resolve_diff_base_sha(repo_root, base_ref)?;
    let prefix = git::resolve_git_prefix(repo_root);
    let (added, modified) = collect_changed_asset_paths(repo_root, &resolved_sha, &prefix)?;
    let budget_matcher = compile_budget_union(budgets);
    let mod_list: Vec<String> = disk_sizes
        .iter()
        .filter(|(rel, _)| modified.contains(rel) && budget_matcher.is_match(rel))
        .map(|(rel, _)| rel.clone())
        .collect();
    let base_sizes = load_base_blob_sizes(repo_root, &resolved_sha, &prefix, &mod_list);

    Ok(disk_sizes
        .into_iter()
        .map(|(rel_path, bytes)| {
            let is_added = added.contains(&rel_path);
            let is_mod = modified.contains(&rel_path);
            AssetFileMeta {
                base_bytes: if is_mod { base_sizes.get(&rel_path).copied() } else { None },
                changed_in_diff: is_added || is_mod,
                rel_path,
                bytes,
            }
        })
        .collect())
}

fn compile_budget_union(budgets: &[AssetBudgetRule]) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for rule in budgets {
        for pat in &rule.paths {
            if let Ok(g) = GlobBuilder::new(pat).literal_separator(true).build() {
                b.add(g);
            }
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

fn collect_changed_asset_paths(
    repo_root: &Path,
    resolved_sha: &str,
    prefix: &str,
) -> Result<(HashSet<String>, HashSet<String>), AppError> {
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--name-status",
        "--no-renames",
        "--diff-filter=AMT",
        resolved_sha,
        "--",
    ];
    if !prefix.is_empty() {
        args.push(".");
    }
    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git diff --name-status failed: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "git diff --name-status failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut added = HashSet::new();
    let mut modified = HashSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let status = parts.next().unwrap_or("").trim();
        let Some(raw) = parts.next() else { continue };
        let Some(rel) = git::strip_git_prefix(raw, prefix) else { continue };
        if status.starts_with('A') || status.starts_with('T') {
            added.insert(rel);
        } else if status.starts_with('M') {
            modified.insert(rel);
        }
    }

    if let Ok(untracked) = Command::new("git")
        .args(["-c", "core.quotePath=false", "ls-files", "--others", "--exclude-standard"])
        .current_dir(repo_root)
        .output()
    {
        if untracked.status.success() {
            for line in String::from_utf8_lossy(&untracked.stdout).lines() {
                let rel = normalize_rel_path(line.trim());
                if !rel.is_empty() {
                    added.insert(rel);
                }
            }
        }
    }
    Ok((added, modified))
}

fn list_staged_index_paths(
    repo_root: &Path,
    prefix: &str,
    excluder: &PathExcluder,
) -> Result<Vec<String>, AppError> {
    let mut args = vec!["-c", "core.quotePath=false", "ls-files", "--cached"];
    if !prefix.is_empty() {
        args.extend(["--", "."]);
    }
    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git ls-files --cached failed: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "git ls-files --cached failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut paths: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| normalize_rel_path(l.trim()))
        .filter(|rel| !rel.is_empty() && !excluder.is_excluded(rel))
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn collect_staged_changed_asset_paths(
    repo_root: &Path,
    base_tree: &str,
    prefix: &str,
) -> Result<(HashSet<String>, HashSet<String>), AppError> {
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-textconv",
        "--name-status",
        "--no-renames",
        "--diff-filter=AMT",
        base_tree,
        "--",
    ];
    if !prefix.is_empty() {
        args.push(".");
    }
    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git diff --cached --name-status failed: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "git diff --cached --name-status failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut added = HashSet::new();
    let mut modified = HashSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let status = parts.next().unwrap_or("").trim();
        let Some(raw) = parts.next() else { continue };
        let Some(rel) = git::strip_git_prefix(raw, prefix) else { continue };
        if status.starts_with('A') || status.starts_with('T') {
            added.insert(rel);
        } else if status.starts_with('M') {
            modified.insert(rel);
        }
    }
    Ok((added, modified))
}

fn load_base_blob_sizes(
    repo_root: &Path,
    resolved_sha: &str,
    prefix: &str,
    rel_paths: &[String],
) -> HashMap<String, u64> {
    load_spec_blob_sizes(repo_root, resolved_sha, prefix, rel_paths)
}

fn load_spec_blob_sizes(
    repo_root: &Path,
    rev_spec: &str,
    prefix: &str,
    rel_paths: &[String],
) -> HashMap<String, u64> {
    if rel_paths.is_empty() {
        return HashMap::new();
    }
    let mut child = match Command::new("git")
        .args(["cat-file", "--batch-check=%(objectsize)"])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return HashMap::new(),
    };
    let Some(mut stdin) = child.stdin.take() else { return HashMap::new() };
    let Some(mut stdout) = child.stdout.take() else { return HashMap::new() };

    let mut raw_out = String::new();
    std::thread::scope(|s| {
        s.spawn(move || {
            for rel in rel_paths {
                if writeln!(stdin, "{rev_spec}:{prefix}{rel}").is_err() {
                    break;
                }
            }
        });
        let _ = stdout.read_to_string(&mut raw_out);
    });
    let Ok(status) = child.wait() else {
        return HashMap::new();
    };
    if !status.success() {
        return HashMap::new();
    }
    let mut sizes = HashMap::new();
    for (rel, line) in rel_paths.iter().zip(raw_out.lines()) {
        if let Ok(n) = line.trim().parse::<u64>() {
            sizes.insert(rel.clone(), n);
        }
    }
    sizes
}
