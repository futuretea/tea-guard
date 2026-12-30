use super::{
    has_commits, is_git_repo, merge_parsed_diff, parse_unified_diff_hunks, resolve_git_prefix,
    show_snapshot, snapshots, strip_git_prefix,
};
use crate::fs::{is_builtin_minified_path, GitAttributes, PathExcluder};
use crate::model::{normalize_rel_path, AppError, DiffBaseline, FileSnapshot, LineRange};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;

pub(crate) const EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub struct StagedSnapshot {
    pub files: Vec<FileSnapshot>,
    pub baseline: DiffBaseline,
    pub has_staged_changes: bool,
}

/// Fail fast if any loaded configuration file (including `extends` ancestors or `baseline.path`)
/// has unstaged working-tree modifications, is untracked, or is staged for deletion.
pub fn check_staged_config_divergence(
    repo_root: &Path,
    config_paths: &[String],
) -> Result<(), AppError> {
    if config_paths.is_empty() || !is_git_repo(repo_root) {
        return Ok(());
    }
    for raw in config_paths {
        let norm = normalize_rel_path(raw);
        if norm.is_empty() || Path::new(raw).is_absolute() {
            continue;
        }
        let out = Command::new("git")
            .args([
                "-c",
                "core.quotePath=false",
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--",
                &norm,
            ])
            .current_dir(repo_root)
            .output()
            .map_err(|e| AppError::Git(format!("git status config check failed: {e}")))?;
        if !out.status.success() {
            return Err(AppError::Git(format!(
                "git status config check failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let bytes = line.as_bytes();
            if bytes.len() < 2 {
                continue;
            }
            let (idx_st, wt_st) = (bytes[0], bytes[1]);
            let diverged = (idx_st == b'?' && wt_st == b'?')
                || wt_st != b' '
                || (idx_st == b'D' && repo_root.join(&norm).exists());
            if diverged {
                return Err(AppError::Config(format!(
                    "staged check aborted: configuration file '{norm}' differs between Git index and working tree; stage or revert it before running `--staged`"
                )));
            }
        }
    }
    Ok(())
}

/// Load a virtual repository snapshot matching the exact Git index (staged blobs for all tracked
/// files, excluding untracked files and unstaged working-tree edits/deletions), plus a
/// `DiffBaseline` comparing the index vs `HEAD` (or `EMPTY_TREE_SHA` on initial commit).
pub fn load_staged_snapshot(
    repo_root: &Path,
    worktree_files: &[FileSnapshot],
    extra_excludes: &[String],
) -> Result<StagedSnapshot, AppError> {
    if !is_git_repo(repo_root) {
        return Err(AppError::Git(
            "`--staged` requires a Git repository".to_string(),
        ));
    }
    let excluder = PathExcluder::new(extra_excludes)?;
    let mut attrs = GitAttributes::load_for_repo(repo_root);
    let prefix = resolve_git_prefix(repo_root);
    let commits_exist = has_commits(repo_root);
    let base_tree = if commits_exist { "HEAD" } else { EMPTY_TREE_SHA };

    let status = collect_staged_status(repo_root, base_tree, &prefix, &excluder, &mut attrs)?;
    let (staged_active, staged_added, staged_deleted, any_staged) = (
        status.active,
        status.added,
        status.deleted,
        status.any_staged,
    );

    if !any_staged {
        return Ok(StagedSnapshot {
            files: worktree_files.to_vec(),
            baseline: DiffBaseline {
                base_ref: base_tree.to_string(),
                is_git_repo: true,
                has_commits: commits_exist,
                ..Default::default()
            },
            has_staged_changes: false,
        });
    }

    // Retain only files present in the Git index and overlay `:0:` blobs for staged and
    // unstaged-modified/deleted tracked files so zero untracked files or nested repos leak in.
    let tracked_index = collect_index_tracked_set(repo_root)?;
    let unstaged_tracked =
        collect_unstaged_tracked_set(repo_root, &prefix, &excluder, &mut attrs)?;

    let mut index_reads = staged_active.clone();
    index_reads.extend(unstaged_tracked);
    let index_blobs = load_index_blobs(repo_root, &prefix, &index_reads);
    let files = build_overlay_files(worktree_files, &index_blobs, &staged_deleted, &tracked_index);
    let scanned_map: HashMap<&str, &FileSnapshot> =
        files.iter().map(|f| (f.rel_path.as_str(), f)).collect();

    let mut baseline = DiffBaseline {
        base_ref: base_tree.to_string(),
        is_git_repo: true,
        has_commits: commits_exist,
        deleted_files: staged_deleted,
        ..Default::default()
    };
    for rel in &staged_active {
        if scanned_map.contains_key(rel.as_str()) {
            baseline.changed_files.insert(rel.clone());
            if staged_added.contains(rel) {
                baseline.added_files.insert(rel.clone());
            }
        }
    }

    collect_staged_hunks(repo_root, base_tree, &prefix, &scanned_map, &mut baseline)?;
    if commits_exist {
        snapshots::load(repo_root, "HEAD", &prefix, &mut baseline);
    }

    Ok(StagedSnapshot {
        files,
        baseline,
        has_staged_changes: true,
    })
}

struct StagedStatus {
    active: BTreeSet<String>,
    added: BTreeSet<String>,
    deleted: BTreeSet<String>,
    any_staged: bool,
}

fn load_parent_gitattributes(repo_root: &Path, rel: &str, attrs: &mut GitAttributes) {
    if let Some((parent, _)) = rel.rsplit_once('/') {
        let mut acc = String::new();
        for seg in parent.split('/') {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            attrs.load_dir_if_present(repo_root, &acc);
        }
    }
}

fn collect_staged_status(
    repo_root: &Path,
    base_tree: &str,
    prefix: &str,
    excluder: &PathExcluder,
    attrs: &mut GitAttributes,
) -> Result<StagedStatus, AppError> {
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-textconv",
        "--name-status",
        "--no-renames",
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
    let mut active = BTreeSet::new();
    let mut added = BTreeSet::new();
    let mut deleted = BTreeSet::new();
    let mut any_staged = false;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let status = parts.next().unwrap_or("").trim();
        let Some(raw) = parts.next() else { continue };
        let Some(rel) = strip_git_prefix(raw, prefix) else {
            continue;
        };
        load_parent_gitattributes(repo_root, &rel, attrs);
        if excluder.is_excluded(&rel) {
            continue;
        }
        any_staged = true;
        if is_builtin_minified_path(&rel) || attrs.is_generated_or_vendored(&rel) {
            continue;
        }
        if status.starts_with('D') {
            deleted.insert(rel);
        } else {
            active.insert(rel.clone());
            if status.starts_with('A') {
                added.insert(rel);
            }
        }
    }
    Ok(StagedStatus {
        active,
        added,
        deleted,
        any_staged,
    })
}

fn collect_index_tracked_set(repo_root: &Path) -> Result<BTreeSet<String>, AppError> {
    let out = Command::new("git")
        .args(["-c", "core.quotePath=false", "ls-files"])
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git ls-files failed: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| normalize_rel_path(l.trim()))
        .filter(|p| !p.is_empty())
        .collect())
}

fn collect_unstaged_tracked_set(
    repo_root: &Path,
    prefix: &str,
    excluder: &PathExcluder,
    attrs: &mut GitAttributes,
) -> Result<BTreeSet<String>, AppError> {
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--name-status",
        "--no-renames",
        "--",
    ];
    if !prefix.is_empty() {
        args.push(".");
    }
    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git diff unstaged check failed: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "git diff unstaged check failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut tracked = BTreeSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let _status = parts.next();
        let Some(raw) = parts.next() else { continue };
        let Some(rel) = strip_git_prefix(raw, prefix) else {
            continue;
        };
        load_parent_gitattributes(repo_root, &rel, attrs);
        if !excluder.is_excluded(&rel)
            && !is_builtin_minified_path(&rel)
            && !attrs.is_generated_or_vendored(&rel)
        {
            tracked.insert(rel);
        }
    }
    Ok(tracked)
}

fn load_index_blobs(
    repo_root: &Path,
    prefix: &str,
    rels: &BTreeSet<String>,
) -> BTreeMap<String, Option<String>> {
    let specs: Vec<String> = rels.iter().map(|r| format!(":0:{prefix}{r}")).collect();
    let batch = if specs.len() > 1 && !specs.iter().any(|s| s.contains('\n')) {
        snapshots::read_batch(repo_root, &specs).ok()
    } else {
        None
    };
    let mut replies = batch.unwrap_or_default().into_iter();
    let mut out = BTreeMap::new();
    for (rel, spec) in rels.iter().zip(specs) {
        let content = replies
            .next()
            .unwrap_or_else(|| show_snapshot(repo_root, &spec))
            .filter(|s| !s.as_bytes().contains(&0));
        out.insert(rel.clone(), content);
    }
    out
}

fn build_overlay_files(
    worktree_files: &[FileSnapshot],
    index_blobs: &BTreeMap<String, Option<String>>,
    staged_deleted: &BTreeSet<String>,
    tracked_index: &BTreeSet<String>,
) -> Vec<FileSnapshot> {
    let mut map: BTreeMap<String, FileSnapshot> = worktree_files
        .iter()
        .filter(|f| tracked_index.contains(&f.rel_path) && !staged_deleted.contains(&f.rel_path))
        .map(|f| (f.rel_path.clone(), f.clone()))
        .collect();
    for (rel, maybe_content) in index_blobs {
        match maybe_content {
            Some(content) => {
                let line_count = content.lines().count();
                map.insert(
                    rel.clone(),
                    FileSnapshot {
                        rel_path: rel.clone(),
                        content: content.clone(),
                        line_count,
                    },
                );
            }
            None => {
                map.remove(rel);
            }
        }
    }
    map.into_values().collect()
}

fn collect_staged_hunks(
    repo_root: &Path,
    base_tree: &str,
    prefix: &str,
    scanned_map: &HashMap<&str, &FileSnapshot>,
    baseline: &mut DiffBaseline,
) -> Result<(), AppError> {
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-textconv",
        "-U0",
        "--no-renames",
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
        .map_err(|e| AppError::Git(format!("git diff --cached -U0 failed: {e}")))?;
    if out.status.success() {
        let parsed = parse_unified_diff_hunks(&String::from_utf8_lossy(&out.stdout));
        merge_parsed_diff(parsed, prefix, scanned_map, baseline);
    }
    for added in &baseline.added_files {
        if let Some(snap) = scanned_map.get(added.as_str()) {
            baseline.changed_hunks.insert(
                added.clone(),
                vec![LineRange {
                    start: 1,
                    end: snap.line_count.max(1),
                }],
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::scan_repo;
    use crate::fs::tests::{init_temp_git_repo, run_git};

    #[test]
    fn staged_snapshot_isolates_index_from_unstaged_edits_deletions_and_untracked_files() {
        let repo = init_temp_git_repo();
        std::fs::write(repo.path().join("a.ts"), "export const a = 1;\n").unwrap();
        std::fs::write(repo.path().join("other.ts"), "export const keep = 1;\n").unwrap();
        std::fs::write(repo.path().join("deleted_wt.ts"), "export const alive = 1;\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "init"]);

        // Stage clean edit to a.ts; dirty a.ts, other.ts, delete deleted_wt.ts, add untracked.ts
        std::fs::write(repo.path().join("a.ts"), "export const a = 2;\n").unwrap();
        run_git(repo.path(), &["add", "a.ts"]);
        std::fs::write(repo.path().join("a.ts"), "export const a = 999;\n").unwrap();
        std::fs::write(repo.path().join("other.ts"), "export const dirty = 999;\n").unwrap();
        std::fs::remove_file(repo.path().join("deleted_wt.ts")).unwrap();
        std::fs::write(repo.path().join("untracked.ts"), "export const u = 1;\n").unwrap();
        // Untracked nested Git repository must not leak into the staged index snapshot
        std::fs::create_dir_all(repo.path().join("nested_repo/.git")).unwrap();
        std::fs::write(
            repo.path().join("nested_repo/leak.ts"),
            "export const leak = 1;\n",
        )
        .unwrap();

        let worktree = scan_repo(repo.path(), &[]).unwrap();
        let staged = load_staged_snapshot(repo.path(), &worktree, &[]).unwrap();
        assert!(staged.has_staged_changes);
        assert_eq!(
            staged.files.iter().find(|f| f.rel_path == "a.ts").unwrap().content,
            "export const a = 2;\n"
        );
        assert_eq!(
            staged.files.iter().find(|f| f.rel_path == "other.ts").unwrap().content,
            "export const keep = 1;\n"
        );
        assert_eq!(
            staged.files.iter().find(|f| f.rel_path == "deleted_wt.ts").unwrap().content,
            "export const alive = 1;\n"
        );
        assert!(staged.files.iter().all(|f| f.rel_path != "untracked.ts"));
        assert!(staged.files.iter().all(|f| !f.rel_path.starts_with("nested_repo/")));
    }

    #[test]
    fn staged_config_divergence_catches_unstaged_untracked_and_extends_parent() {
        let repo = init_temp_git_repo();
        std::fs::write(repo.path().join("base.yaml"), "version: 1\n").unwrap();
        std::fs::write(
            repo.path().join("tea-guard.yaml"),
            "version: 1\nextends: ['base.yaml']\n",
        )
        .unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "init"]);

        let chain = vec!["base.yaml".to_string(), "tea-guard.yaml".to_string()];
        assert!(check_staged_config_divergence(repo.path(), &chain).is_ok());

        // Unstaged edit to parent config triggers error
        std::fs::write(repo.path().join("base.yaml"), "version: 1\nextends_defaults: false\n")
            .unwrap();
        assert!(check_staged_config_divergence(repo.path(), &chain).is_err());

        run_git(repo.path(), &["add", "base.yaml"]);
        assert!(check_staged_config_divergence(repo.path(), &chain).is_ok());

        // Untracked config triggers error
        std::fs::write(repo.path().join("extra.yaml"), "version: 1\n").unwrap();
        assert!(check_staged_config_divergence(repo.path(), &["extra.yaml".to_string()]).is_err());
    }
}
