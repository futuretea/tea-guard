use crate::model::{
    normalize_rel_path, AppError, CommitEntry, DiffBaseline, FileSnapshot, GitHistory, LineRange,
};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::{Command, Stdio};

mod snapshots;
mod staged;

pub(crate) use staged::EMPTY_TREE_SHA;
pub use staged::{check_staged_config_divergence, load_staged_snapshot, StagedSnapshot};

pub fn is_git_repo(repo_root: &Path) -> bool {
    let out = Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(repo_root)
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim() == "true",
        _ => false,
    }
}

pub fn has_commits(repo_root: &Path) -> bool {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(repo_root)
        .output();
    matches!(out, Ok(o) if o.status.success())
}

fn git_rev_parse_clean(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn canonicalize_relative(base: &Path, raw: &str) -> Option<std::path::PathBuf> {
    let cand = Path::new(raw);
    let joined = if cand.is_absolute() {
        cand.to_path_buf()
    } else {
        base.join(cand)
    };
    std::fs::canonicalize(joined).ok()
}

/// Resolve the canonical shared Git common directory when `repo_root` is a verified Git worktree root.
/// Rejects `.git` symlinks and forged `.git` files by verifying bidirectional worktree registration.
pub fn resolve_git_common_dir(repo_root: &Path) -> Option<std::path::PathBuf> {
    let canon_root = std::fs::canonicalize(repo_root).ok()?;
    let dot_git = canon_root.join(".git");
    let dot_git_meta = std::fs::symlink_metadata(&dot_git).ok()?;
    if dot_git_meta.file_type().is_symlink() {
        return None;
    }

    let top = git_rev_parse_clean(&canon_root, &["rev-parse", "--show-toplevel"])?;
    if std::fs::canonicalize(&top).ok()? != canon_root {
        return None;
    }
    let common_raw = git_rev_parse_clean(&canon_root, &["rev-parse", "--git-common-dir"])?;
    let canon_common = canonicalize_relative(&canon_root, &common_raw)?;

    if dot_git_meta.file_type().is_dir() {
        let canon_dot_git = std::fs::canonicalize(&dot_git).ok()?;
        return (canon_common == canon_dot_git).then_some(canon_common);
    }
    if !dot_git_meta.file_type().is_file() {
        return None;
    }

    // Linked worktree: verify the target common_dir registers this exact worktree root back.
    let git_dir_raw = git_rev_parse_clean(&canon_root, &["rev-parse", "--git-dir"])?;
    let canon_git_dir = canonicalize_relative(&canon_root, &git_dir_raw)?;
    let worktrees_dir = std::fs::canonicalize(canon_common.join("worktrees")).ok()?;
    if canon_git_dir.parent() != Some(worktrees_dir.as_path()) {
        return None;
    }
    let backref_raw = std::fs::read_to_string(canon_git_dir.join("gitdir")).ok()?;
    let backref_path = canonicalize_relative(&canon_git_dir, backref_raw.trim())?;
    (backref_path.parent() == Some(canon_root.as_path())).then_some(canon_common)
}

pub(super) fn resolve_git_prefix(repo_root: &Path) -> String {
    let out = Command::new("git")
        .args(["rev-parse", "--show-prefix"])
        .current_dir(repo_root)
        .output();
    let Ok(o) = out else {
        return String::new();
    };
    if !o.status.success() {
        return String::new();
    }
    let norm = normalize_rel_path(String::from_utf8_lossy(&o.stdout).trim());
    if norm.is_empty() {
        String::new()
    } else {
        format!("{norm}/")
    }
}

pub(super) fn strip_git_prefix(raw: &str, prefix: &str) -> Option<String> {
    let norm = normalize_rel_path(raw.trim());
    if norm.is_empty() {
        return None;
    }
    if prefix.is_empty() {
        return Some(norm);
    }
    norm.strip_prefix(prefix).map(normalize_rel_path).filter(|p| !p.is_empty())
}

fn resolve_commit_sha(repo_root: &Path, rev: &str) -> Result<String, AppError> {
    if rev.is_empty() || rev.starts_with('-') || rev.chars().any(|c| c.is_control()) {
        return Err(AppError::Git(format!("invalid git ref: '{rev}'")));
    }
    let spec = format!("{rev}^{{commit}}");
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "--end-of-options", &spec])
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("failed to execute git: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "unable to resolve git ref '{rev}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub(super) fn resolve_diff_base_sha(
    repo_root: &Path,
    rev: &str,
) -> Result<(String, Option<(String, String)>), AppError> {
    let Some((left, right)) = rev.split_once("...") else {
        return Ok((resolve_commit_sha(repo_root, rev)?, None));
    };
    if left.is_empty() || right.contains("...") {
        return Err(AppError::Git(format!(
            "invalid merge-base diff spec '{rev}'; expected `<base>...` or `<base>...HEAD`"
        )));
    }
    if !right.is_empty() && right != "HEAD" {
        return Err(AppError::Git(format!(
            "unsupported diff range '{rev}': `tea-guard check` compares against the working tree, so only `<base>...` or `<base>...HEAD` is supported"
        )));
    }
    let base_sha = resolve_commit_sha(repo_root, left)?;
    let out = Command::new("git")
        .args(["merge-base", &base_sha, "HEAD"])
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("failed to execute git merge-base: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Git(format!(
            "unable to compute merge-base between '{left}' and HEAD (if this is a shallow clone, fetch more history or run with `--all`): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let merged = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if merged.is_empty() {
        return Err(AppError::Git(format!(
            "no common ancestor found between '{left}' and HEAD (try fetching more history or running with `--all`)"
        )));
    }
    Ok((merged, Some((left.to_string(), base_sha))))
}

fn list_tree_files(
    repo_root: &Path,
    rev_sha: &str,
    prefix: &str,
    excluder: &super::PathExcluder,
) -> Option<std::collections::BTreeSet<String>> {
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "ls-tree",
        "-r",
        "--full-name",
        "--name-only",
        rev_sha,
    ];
    if !prefix.is_empty() {
        args.extend(["--", "."]);
    }
    let out = Command::new("git").args(&args).current_dir(repo_root).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let files = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| strip_git_prefix(line, prefix))
        .filter(|rel| !excluder.is_excluded(rel))
        .collect();
    Some(files)
}

/// Load diff baseline against `base_ref` (working tree vs `base_ref` + untracked files).
pub fn load_diff_baseline(
    repo_root: &Path,
    base_ref: &str,
    scanned_files: &[FileSnapshot],
    extra_excludes: &[String],
) -> Result<DiffBaseline, AppError> {
    load_diff_baseline_scoped(repo_root, base_ref, scanned_files, extra_excludes, &[])
}

/// Load diff baseline restricted to specific repository-relative target files (for `--files` fast mode).
pub fn load_diff_baseline_for_files(
    repo_root: &Path,
    base_ref: &str,
    target_files: &[FileSnapshot],
    extra_excludes: &[String],
) -> Result<DiffBaseline, AppError> {
    if target_files.is_empty() {
        return Ok(DiffBaseline {
            base_ref: base_ref.to_string(),
            is_git_repo: is_git_repo(repo_root),
            has_commits: has_commits(repo_root),
            ..Default::default()
        });
    }
    let pathspecs: Vec<&str> = target_files.iter().map(|f| f.rel_path.as_str()).collect();
    load_diff_baseline_scoped(repo_root, base_ref, target_files, extra_excludes, &pathspecs)
}

fn load_diff_baseline_scoped(
    repo_root: &Path,
    base_ref: &str,
    scanned_files: &[FileSnapshot],
    extra_excludes: &[String],
    pathspecs: &[&str],
) -> Result<DiffBaseline, AppError> {
    if !is_git_repo(repo_root) {
        return Err(AppError::Git("target directory is not a git repository".into()));
    }
    let excluder = super::PathExcluder::new(extra_excludes)?;
    let (resolved_sha, base_tip) = resolve_diff_base_sha(repo_root, base_ref)?;
    let prefix = resolve_git_prefix(repo_root);
    let (base_tip_ref, base_tip_files) = match base_tip {
        Some((label, tip_sha)) if pathspecs.is_empty() => {
            let files = list_tree_files(repo_root, &tip_sha, &prefix, &excluder);
            (Some(label), files)
        }
        _ => (None, None),
    };
    let scanned_map: HashMap<&str, &FileSnapshot> =
        scanned_files.iter().map(|f| (f.rel_path.as_str(), f)).collect();
    let mut baseline = DiffBaseline {
        base_ref: base_ref.to_string(),
        base_tip_ref,
        base_tip_files,
        is_git_repo: true,
        has_commits: true,
        ..Default::default()
    };

    collect_changed_status(
        repo_root, &resolved_sha, &prefix, pathspecs, &scanned_map, &excluder, &mut baseline,
    )?;
    collect_untracked_files(repo_root, pathspecs, &scanned_map, &mut baseline)?;
    collect_diff_hunks(repo_root, &resolved_sha, &prefix, pathspecs, &scanned_map, &mut baseline)?;
    snapshots::load(repo_root, &resolved_sha, &prefix, &mut baseline);
    Ok(baseline)
}

fn collect_changed_status(
    repo_root: &Path,
    resolved_sha: &str,
    prefix: &str,
    pathspecs: &[&str],
    scanned_map: &HashMap<&str, &FileSnapshot>,
    excluder: &super::PathExcluder,
    baseline: &mut DiffBaseline,
) -> Result<(), AppError> {
    let mut args = vec![
        "-c", "core.quotePath=false", "diff", "--no-ext-diff", "--no-textconv",
        "--name-status", "--no-renames", resolved_sha, "--",
    ];
    if !pathspecs.is_empty() {
        args.extend_from_slice(pathspecs);
    } else if !prefix.is_empty() {
        args.push(".");
    }
    let status_out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git diff --name-status failed: {e}")))?;
    if !status_out.status.success() {
        return Err(AppError::Git(format!(
            "git diff --name-status failed: {}",
            String::from_utf8_lossy(&status_out.stderr).trim()
        )));
    }
    for line in String::from_utf8_lossy(&status_out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let status = parts.next().unwrap_or("").trim();
        let Some(raw) = parts.next() else { continue };
        let Some(rel) = strip_git_prefix(raw, prefix) else { continue };
        if status.starts_with('D') {
            if !excluder.is_excluded(&rel) {
                baseline.deleted_files.insert(rel);
            }
            continue;
        }
        if !scanned_map.contains_key(rel.as_str()) {
            continue;
        }
        baseline.changed_files.insert(rel.clone());
        if status.starts_with('A') {
            baseline.added_files.insert(rel);
        }
    }
    Ok(())
}

fn collect_untracked_files(
    repo_root: &Path,
    pathspecs: &[&str],
    scanned_map: &HashMap<&str, &FileSnapshot>,
    baseline: &mut DiffBaseline,
) -> Result<(), AppError> {
    let mut args = vec!["-c", "core.quotePath=false", "ls-files", "--others", "--exclude-standard"];
    if !pathspecs.is_empty() {
        args.push("--");
        args.extend_from_slice(pathspecs);
    }
    let untracked_out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git ls-files failed: {e}")))?;
    if untracked_out.status.success() {
        for line in String::from_utf8_lossy(&untracked_out.stdout).lines() {
            let rel = normalize_rel_path(line.trim());
            if let Some(snap) = scanned_map.get(rel.as_str()) {
                baseline.changed_files.insert(rel.clone());
                baseline.added_files.insert(rel.clone());
                baseline.changed_hunks.insert(rel, vec![LineRange { start: 1, end: snap.line_count.max(1) }]);
            }
        }
    }
    Ok(())
}

fn merge_parsed_diff(
    parsed: ParsedDiff,
    prefix: &str,
    scanned_map: &HashMap<&str, &FileSnapshot>,
    baseline: &mut DiffBaseline,
) {
    for (raw_rel, ranges) in parsed.hunks {
        if let Some(rel) = strip_git_prefix(&raw_rel, prefix) {
            if scanned_map.contains_key(rel.as_str()) {
                baseline.changed_hunks.entry(rel).or_default().extend(ranges);
            }
        }
    }
    for (raw_rel, anchors) in parsed.deletions {
        if let Some(rel) = strip_git_prefix(&raw_rel, prefix) {
            if scanned_map.contains_key(rel.as_str()) {
                baseline.deletion_anchors.entry(rel).or_default().extend(anchors);
            }
        }
    }
    for (raw_rel, lines) in parsed.deleted_lines {
        if let Some(rel) = strip_git_prefix(&raw_rel, prefix) {
            if scanned_map.contains_key(rel.as_str()) || baseline.deleted_files.contains(&rel) {
                baseline.deleted_lines.entry(rel).or_default().extend(lines);
            }
        }
    }
}

fn collect_diff_hunks(
    repo_root: &Path,
    resolved_sha: &str,
    prefix: &str,
    pathspecs: &[&str],
    scanned_map: &HashMap<&str, &FileSnapshot>,
    baseline: &mut DiffBaseline,
) -> Result<(), AppError> {
    let mut args = vec![
        "-c", "core.quotePath=false", "diff", "--no-ext-diff", "--no-textconv",
        "-U0", "--no-renames", resolved_sha, "--",
    ];
    if !pathspecs.is_empty() {
        args.extend_from_slice(pathspecs);
    } else if !prefix.is_empty() {
        args.push(".");
    }
    let diff_out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git diff -U0 failed: {e}")))?;
    if diff_out.status.success() {
        let parsed = parse_unified_diff_hunks(&String::from_utf8_lossy(&diff_out.stdout));
        merge_parsed_diff(parsed, prefix, scanned_map, baseline);
    }
    for added in &baseline.added_files {
        if let Some(snap) = scanned_map.get(added.as_str()) {
            baseline.changed_hunks.insert(added.clone(), vec![LineRange { start: 1, end: snap.line_count.max(1) }]);
        }
    }
    Ok(())
}

fn spawn_blob_batch(repo_root: &Path) -> std::io::Result<std::process::Child> {
    Command::new("git")
        .args(["cat-file", "--batch=%(objecttype) %(objectsize)"])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}

fn show_snapshot(repo_root: &Path, spec: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["show", spec])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

enum ParsedHunk {
    Added(LineRange),
    DeletedAt(usize),
}

#[derive(Default)]
struct ParsedDiff {
    hunks: BTreeMap<String, Vec<LineRange>>,
    deletions: BTreeMap<String, Vec<usize>>,
    deleted_lines: BTreeMap<String, Vec<String>>,
}

fn parse_unified_diff_hunks(diff_text: &str) -> ParsedDiff {
    let mut out = ParsedDiff::default();
    let mut current_new_file: Option<String> = None;
    let mut current_old_file: Option<String> = None;
    let mut in_hunk = false;

    for line in diff_text.lines() {
        if line.starts_with("diff --git ") {
            in_hunk = false;
            current_old_file = None;
            current_new_file = None;
        } else if !in_hunk && line.starts_with("--- ") {
            let rest = &line[4..];
            current_old_file = (rest != "/dev/null")
                .then(|| normalize_rel_path(rest.strip_prefix("a/").unwrap_or(rest).trim()));
        } else if !in_hunk && line.starts_with("+++ ") {
            let rest = &line[4..];
            current_new_file = (rest != "/dev/null")
                .then(|| normalize_rel_path(rest.strip_prefix("b/").unwrap_or(rest).trim()));
        } else if line.starts_with("@@ ") {
            in_hunk = true;
            if let Some(ref file) = current_new_file {
                match parse_hunk_new_range(line) {
                    Some(ParsedHunk::Added(range)) => {
                        out.hunks.entry(file.clone()).or_default().push(range);
                    }
                    Some(ParsedHunk::DeletedAt(anchor)) => {
                        out.deletions.entry(file.clone()).or_default().push(anchor);
                    }
                    None => {}
                }
            }
        } else if in_hunk {
            if let Some(removed) = line.strip_prefix('-') {
                if let Some(ref file) = current_old_file {
                    out.deleted_lines
                        .entry(file.clone())
                        .or_default()
                        .push(removed.to_string());
                }
            }
        }
    }
    out
}

fn parse_hunk_new_range(header: &str) -> Option<ParsedHunk> {
    // Format: @@ -old_start,old_count +new_start,new_count @@
    let plus_part = header.split('+').nth(1)?;
    let coords = plus_part.split_whitespace().next()?;
    let mut nums = coords.split(',');
    let start: usize = nums.next()?.parse().ok()?;
    let count: usize = match nums.next() {
        Some(c) => c.parse().ok()?,
        None => 1,
    };
    if count == 0 {
        return (start > 0).then_some(ParsedHunk::DeletedAt(start));
    }
    Some(ParsedHunk::Added(LineRange {
        start,
        end: start + count - 1,
    }))
}

fn is_fix_subject(subject: &str) -> bool {
    let lower = subject.trim().to_ascii_lowercase();
    lower.starts_with("fix:")
        || lower.starts_with("fix(")
        || lower.starts_with("fix ")
        || lower.starts_with("bugfix")
        || lower.starts_with("hotfix")
}

/// Load read-only Git commit history for radar entropy analysis.
/// Degrades gracefully when `.git` is missing or repo has no commits.
pub fn load_git_history(repo_root: &Path, window_days: usize, max_commits: usize) -> GitHistory {
    if !is_git_repo(repo_root) {
        return GitHistory { is_git_repo: false, has_commits: false, commits: Vec::new() };
    }
    if !has_commits(repo_root) {
        return GitHistory { is_git_repo: true, has_commits: false, commits: Vec::new() };
    }
    let prefix = resolve_git_prefix(repo_root);
    let since = format!("{window_days}.days.ago");
    let max_arg = max_commits.to_string();
    let since_arg = format!("--since={since}");
    let mut args = vec![
        "-c", "core.quotePath=false", "log", "--no-merges", "--no-renames", "--numstat",
        &since_arg, "-n", &max_arg, "--format=__TEA_GUARD_COMMIT__%n%H%n%s",
    ];
    if !prefix.is_empty() {
        args.push("--");
        args.push(".");
    }
    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output();

    let commits = match out {
        Ok(o) if o.status.success() => parse_git_log_commits(&String::from_utf8_lossy(&o.stdout), &prefix),
        _ => Vec::new(),
    };
    GitHistory { is_git_repo: true, has_commits: true, commits }
}

fn parse_git_log_commits(stdout: &str, prefix: &str) -> Vec<CommitEntry> {
    let mut commits = Vec::new();
    let mut lines = stdout.lines().peekable();
    while let Some(line) = lines.next() {
        if line != "__TEA_GUARD_COMMIT__" {
            continue;
        }
        let (Some(h), Some(s)) = (lines.next(), lines.next()) else { break };
        let (hash, subject) = (h.trim().to_string(), s.trim().to_string());
        let is_fix = is_fix_subject(&subject);
        let mut files = Vec::new();
        while let Some(&next_line) = lines.peek() {
            if next_line == "__TEA_GUARD_COMMIT__" {
                break;
            }
            let l = lines.next().unwrap();
            if l.trim().is_empty() {
                continue;
            }
            let mut cols = l.split('\t');
            let added = cols.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let deleted = cols.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            if let Some(path) = cols.next() {
                if let Some(rel) = strip_git_prefix(path, prefix) {
                    files.push((rel, added, deleted));
                }
            }
        }
        let raw_file_count = files.len();
        commits.push(CommitEntry { hash, subject, is_fix, files, raw_file_count });
    }
    commits
}
