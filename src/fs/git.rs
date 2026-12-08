use crate::model::{
    normalize_rel_path, AppError, CommitEntry, DiffBaseline, FileSnapshot, GitHistory, LineRange,
};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;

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

/// Load diff baseline against `base_ref` (working tree vs `base_ref` + untracked files).
pub fn load_diff_baseline(
    repo_root: &Path,
    base_ref: &str,
    scanned_files: &[FileSnapshot],
) -> Result<DiffBaseline, AppError> {
    if !is_git_repo(repo_root) {
        return Err(AppError::Git("target directory is not a git repository".into()));
    }
    let resolved_sha = resolve_commit_sha(repo_root, base_ref)?;

    let scanned_map: HashMap<&str, &FileSnapshot> = scanned_files
        .iter()
        .map(|f| (f.rel_path.as_str(), f))
        .collect();

    let mut baseline = DiffBaseline {
        base_ref: base_ref.to_string(),
        is_git_repo: true,
        has_commits: true,
        ..Default::default()
    };

    // 1. Collect name-status changes against resolved commit SHA
    let status_out = Command::new("git")
        .args([
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-status",
            "--no-renames",
            &resolved_sha,
            "--",
        ])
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
        let raw_path = match parts.next() {
            Some(p) => normalize_rel_path(p.trim()),
            None => continue,
        };
        if status.starts_with('D') || !scanned_map.contains_key(raw_path.as_str()) {
            continue;
        }
        baseline.changed_files.insert(raw_path.clone());
        if status.starts_with('A') {
            baseline.added_files.insert(raw_path);
        }
    }

    // 2. Collect untracked non-ignored files
    let untracked_out = Command::new("git")
        .args([
            "-c",
            "core.quotePath=false",
            "ls-files",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git ls-files failed: {e}")))?;
    if untracked_out.status.success() {
        for line in String::from_utf8_lossy(&untracked_out.stdout).lines() {
            let rel = normalize_rel_path(line.trim());
            if let Some(snap) = scanned_map.get(rel.as_str()) {
                baseline.changed_files.insert(rel.clone());
                baseline.added_files.insert(rel.clone());
                let end = snap.line_count.max(1);
                baseline
                    .changed_hunks
                    .insert(rel, vec![LineRange { start: 1, end }]);
            }
        }
    }

    // 3. Parse unified diff hunks (-U0)
    let diff_out = Command::new("git")
        .args([
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "-U0",
            "--no-renames",
            &resolved_sha,
            "--",
        ])
        .current_dir(repo_root)
        .output()
        .map_err(|e| AppError::Git(format!("git diff -U0 failed: {e}")))?;
    if diff_out.status.success() {
        let parsed_hunks = parse_unified_diff_hunks(&String::from_utf8_lossy(&diff_out.stdout));
        for (rel, ranges) in parsed_hunks {
            if scanned_map.contains_key(rel.as_str()) {
                baseline.changed_hunks.entry(rel).or_default().extend(ranges);
            }
        }
    }

    // Ensure added files have full-file hunk ranges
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

    // 4. Load base content snapshots for modified (non-added) files
    for rel in &baseline.changed_files {
        if baseline.added_files.contains(rel) {
            continue;
        }
        let spec = format!("{resolved_sha}:{rel}");
        if let Ok(out) = Command::new("git")
            .args(["show", &spec])
            .current_dir(repo_root)
            .output()
        {
            if out.status.success() {
                if let Ok(base_text) = String::from_utf8(out.stdout) {
                    let count = base_text.lines().count();
                    baseline.base_line_counts.insert(rel.clone(), count);
                    baseline.base_contents.insert(rel.clone(), base_text);
                }
            }
        }
    }

    Ok(baseline)
}

fn parse_unified_diff_hunks(diff_text: &str) -> BTreeMap<String, Vec<LineRange>> {
    let mut map: BTreeMap<String, Vec<LineRange>> = BTreeMap::new();
    let mut current_file: Option<String> = None;

    for line in diff_text.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            if rest == "/dev/null" {
                current_file = None;
            } else {
                let trimmed = rest.strip_prefix("b/").unwrap_or(rest).trim();
                current_file = Some(normalize_rel_path(trimmed));
            }
        } else if line.starts_with("@@ ") {
            if let Some(ref file) = current_file {
                if let Some(range) = parse_hunk_new_range(line) {
                    map.entry(file.clone()).or_default().push(range);
                }
            }
        }
    }
    map
}

fn parse_hunk_new_range(header: &str) -> Option<LineRange> {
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
        return None;
    }
    Some(LineRange {
        start,
        end: start + count - 1,
    })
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
        return GitHistory {
            is_git_repo: false,
            has_commits: false,
            commits: Vec::new(),
        };
    }
    if !has_commits(repo_root) {
        return GitHistory {
            is_git_repo: true,
            has_commits: false,
            commits: Vec::new(),
        };
    }

    let since = format!("{window_days}.days.ago");
    let max_arg = max_commits.to_string();
    let out = Command::new("git")
        .args([
            "-c",
            "core.quotePath=false",
            "log",
            "--no-merges",
            "--no-renames",
            "--numstat",
            &format!("--since={since}"),
            "-n",
            &max_arg,
            "--format=__TEA_GUARD_COMMIT__%n%H%n%s",
        ])
        .current_dir(repo_root)
        .output();

    let stdout = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => {
            return GitHistory {
                is_git_repo: true,
                has_commits: true,
                commits: Vec::new(),
            };
        }
    };

    let mut commits = Vec::new();
    let mut lines = stdout.lines().peekable();
    while let Some(line) = lines.next() {
        if line != "__TEA_GUARD_COMMIT__" {
            continue;
        }
        let hash = match lines.next() {
            Some(h) => h.trim().to_string(),
            None => break,
        };
        let subject = match lines.next() {
            Some(s) => s.trim().to_string(),
            None => break,
        };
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
                files.push((normalize_rel_path(path.trim()), added, deleted));
            }
        }
        commits.push(CommitEntry {
            hash,
            subject,
            is_fix,
            files,
        });
    }

    GitHistory {
        is_git_repo: true,
        has_commits: true,
        commits,
    }
}
