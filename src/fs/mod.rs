pub mod assets;
pub mod classfiles;
pub mod git;
mod gitattributes;

pub use gitattributes::GitAttributes;

use crate::model::{normalize_rel_path, AppError, FileSnapshot};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use rayon::prelude::*;
use std::path::{Path, PathBuf};

pub(super) const BUILTIN_EXCLUDED_DIRS: &[&str] = &[
    "node_modules",
    "vendor",
    "third_party",
    ".git",
    "dist",
    ".next",
    "target",
    "__pycache__",
];

const BUILTIN_EXCLUDED_LOCKFILES: &[&str] = &[
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "Cargo.lock",
    "go.sum",
];

const BUILTIN_EXCLUDED_MINIFIED_SUFFIXES: &[&str] = &[
    ".min.js",
    ".min.mjs",
    ".min.cjs",
    ".min.css",
    ".bundle.js",
];

pub struct PathExcluder {
    extra: GlobSet,
}

impl PathExcluder {
    pub fn new(extra_excludes: &[String]) -> Result<Self, AppError> {
        Ok(Self {
            extra: build_exclude_set(extra_excludes)?,
        })
    }

    pub fn is_excluded(&self, rel_path: &str) -> bool {
        let normalized = normalize_rel_path(rel_path);
        normalized.is_empty()
            || is_builtin_excluded_path(&normalized)
            || self.extra.is_match(&normalized)
    }
}

fn build_exclude_set(extra_excludes: &[String]) -> Result<GlobSet, AppError> {
    let mut builder = GlobSetBuilder::new();
    for pat in extra_excludes {
        let glob = GlobBuilder::new(pat)
            .literal_separator(true)
            .build()
            .map_err(|e| AppError::Config(format!("invalid exclude glob '{pat}': {e}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|e| AppError::Config(format!("failed to compile exclude globs: {e}")))
}

fn is_builtin_excluded_path(rel_path: &str) -> bool {
    for segment in rel_path.split('/') {
        if BUILTIN_EXCLUDED_DIRS.contains(&segment) {
            return true;
        }
    }
    if let Some(file_name) = rel_path.rsplit('/').next() {
        if file_name.ends_with(".lock") || BUILTIN_EXCLUDED_LOCKFILES.contains(&file_name) {
            return true;
        }
    }
    false
}

pub(crate) fn is_builtin_minified_path(rel_path: &str) -> bool {
    rel_path.rsplit('/').next().is_some_and(|file_name| {
        let lower = file_name.to_ascii_lowercase();
        BUILTIN_EXCLUDED_MINIFIED_SUFFIXES
            .iter()
            .any(|sfx| lower.ends_with(sfx))
    })
}

/// Scan repository text files in parallel using `ignore` + `rayon`.
/// Respects `.gitignore`, built-in excludes (dirs + lockfiles), and extra config excludes.
/// Skips binary/non-UTF-8 files gracefully and returns deterministically sorted snapshots.
pub fn scan_repo(
    repo_root: &Path,
    extra_excludes: &[String],
) -> Result<Vec<FileSnapshot>, AppError> {
    let excluder = PathExcluder::new(extra_excludes)?;
    let mut git_attrs = GitAttributes::load_for_repo(repo_root);
    let mut walker_builder = WalkBuilder::new(repo_root);
    walker_builder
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

    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for entry_res in walker_builder.build() {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let abs_path = entry.path();
        if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
            if let Ok(r) = abs_path.strip_prefix(repo_root) {
                let rel_dir = normalize_rel_path(&r.to_string_lossy());
                if !rel_dir.is_empty() {
                    git_attrs.load_dir_if_present(repo_root, &rel_dir);
                }
            }
            continue;
        }
        if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
            continue;
        }
        let rel = match abs_path.strip_prefix(repo_root) {
            Ok(r) => normalize_rel_path(&r.to_string_lossy()),
            Err(_) => continue,
        };
        if excluder.is_excluded(&rel) || is_builtin_minified_path(&rel) {
            continue;
        }
        candidates.push((rel, abs_path.to_path_buf()));
    }
    candidates.retain(|(rel, _)| !git_attrs.is_generated_or_vendored(rel));

    let mut snapshots: Vec<FileSnapshot> = candidates
        .into_par_iter()
        .filter_map(|(rel_path, abs_path)| {
            let bytes = std::fs::read(&abs_path).ok()?;
            // Skip binary files containing NUL byte or invalid UTF-8
            if bytes.contains(&0) {
                return None;
            }
            let content = String::from_utf8(bytes).ok()?;
            let line_count = content.lines().count();
            Some(FileSnapshot {
                rel_path,
                content,
                line_count,
            })
        })
        .collect();

    snapshots.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::TempDir;

    pub(super) fn run_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git command should run");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    pub(super) fn init_temp_git_repo() -> TempDir {
        let dir = TempDir::new().unwrap();
        run_git(dir.path(), &["init"]);
        run_git(dir.path(), &["config", "user.email", "test@example.com"]);
        run_git(dir.path(), &["config", "user.name", "Test User"]);
        dir
    }

    #[test]
    fn scan_repo_respects_gitignore_and_builtin_excludes() {
        let dir = init_temp_git_repo();
        std::fs::write(dir.path().join(".gitignore"), "ignored.ts\n").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(dir.path().join("third_party/lib")).unwrap();
        std::fs::write(dir.path().join("src/main.ts"), "export const x = 1;\n").unwrap();
        std::fs::write(dir.path().join("src/vendor.min.js"), "function a(){}\n").unwrap();
        std::fs::write(dir.path().join("src/pdf.min.mjs"), "export default 1;\n").unwrap();
        std::fs::write(dir.path().join("third_party/lib/a.go"), "package lib\n").unwrap();
        std::fs::write(dir.path().join("ignored.ts"), "export const y = 2;\n").unwrap();
        std::fs::write(dir.path().join("node_modules/pkg/index.js"), "module.exports = 1;\n")
            .unwrap();
        std::fs::write(dir.path().join("Cargo.lock"), "lockfile\n").unwrap();
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "lockfile\n").unwrap();
        std::fs::write(dir.path().join("bin.dat"), [0u8, 1, 2, 3]).unwrap();

        let files = scan_repo(dir.path(), &["**/*.gen.ts".to_string()]).unwrap();
        let rels: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert!(rels.contains(&"src/main.ts"));
        assert!(!rels.contains(&"src/vendor.min.js"));
        assert!(!rels.contains(&"src/pdf.min.mjs"));
        assert!(!rels.contains(&"third_party/lib/a.go"));
        assert!(!rels.contains(&"ignored.ts"));
        assert!(!rels.contains(&"node_modules/pkg/index.js"));
        assert!(!rels.contains(&"Cargo.lock"));
        assert!(!rels.contains(&"pnpm-lock.yaml"));
        assert!(!rels.contains(&"bin.dat"));
    }

    #[test]
    fn git_baseline_captures_modified_hunks_untracked_and_degrades_without_git() {
        // 1. Non-git directory degrades gracefully
        let plain = TempDir::new().unwrap();
        std::fs::write(plain.path().join("a.ts"), "const a = 1;\n").unwrap();
        assert!(!git::is_git_repo(plain.path()));
        let hist = git::load_git_history(plain.path(), 14, 200);
        assert!(!hist.is_git_repo);
        assert!(hist.commits.is_empty());

        // 2. Real git repo with modified + untracked files
        let repo = init_temp_git_repo();
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        std::fs::write(repo.path().join("src/a.ts"), "line1\nline2\nline3\n").unwrap();
        std::fs::write(repo.path().join("src/doomed.ts"), "export const d = 1;\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "feat: initial"]);

        // Modify line 2, delete doomed.ts, and add an untracked file
        std::fs::write(
            repo.path().join("src/a.ts"),
            "line1\nline2-mod\nline2-extra\nline3\n",
        )
        .unwrap();
        std::fs::remove_file(repo.path().join("src/doomed.ts")).unwrap();
        std::fs::write(repo.path().join("src/new.ts"), "a\nb\n").unwrap();

        let scanned = scan_repo(repo.path(), &[]).unwrap();
        let baseline = git::load_diff_baseline(repo.path(), "HEAD", &scanned, &[]).unwrap();
        assert!(baseline.is_git_repo);
        assert!(baseline.has_commits);
        assert!(baseline.changed_files.contains("src/a.ts"));
        assert!(baseline.changed_files.contains("src/new.ts"));
        assert!(baseline.added_files.contains("src/new.ts"));
        assert!(baseline.deleted_files.contains("src/doomed.ts"));
        assert!(!baseline.added_files.contains("src/a.ts"));
        assert_eq!(baseline.base_line_counts.get("src/a.ts"), Some(&3));
        assert!(baseline.is_line_changed("src/a.ts", 2));
        assert!(baseline.is_line_changed("src/a.ts", 3));
        assert!(!baseline.is_line_changed("src/a.ts", 1));
        assert!(baseline.is_line_changed("src/new.ts", 1));
        assert!(baseline.is_line_changed("src/new.ts", 2));

        // Invalid explicit base_ref returns AppError::Git
        let err = git::load_diff_baseline(repo.path(), "nonexistent-ref-xyz", &scanned, &[]);
        assert!(matches!(err, Err(AppError::Git(_))));
    }

    #[test]
    fn git_history_detects_fix_commits() {
        let repo = init_temp_git_repo();
        std::fs::create_dir_all(repo.path().join("src/db")).unwrap();
        std::fs::write(repo.path().join("src/db/a.ts"), "v1\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "feat: add db"]);

        std::fs::write(repo.path().join("src/db/a.ts"), "v2\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "fix(db): handle timeout"]);

        let hist = git::load_git_history(repo.path(), 14, 200);
        assert!(hist.is_git_repo);
        assert!(hist.has_commits);
        assert_eq!(hist.commits.len(), 2);
        assert!(hist.commits[0].is_fix);
        assert!(!hist.commits[1].is_fix);
        assert_eq!(hist.commits[0].files[0].0, "src/db/a.ts");
    }

    #[test]
    fn diff_three_dot_resolves_merge_base_and_rejects_non_head_rhs() {
        let repo = init_temp_git_repo();
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        std::fs::write(repo.path().join("src/a.ts"), "l1\nl2\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "feat: base"]);
        let base_branch = String::from_utf8(
            Command::new("git")
                .args(["rev-parse", "--abbrev-ref", "HEAD"])
                .current_dir(repo.path())
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();

        run_git(repo.path(), &["checkout", "-b", "feature/test"]);
        std::fs::write(repo.path().join("src/a.ts"), "l1\nl2\nl3\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "feat: branch commit"]);
        // Advance base branch independently to ensure merge-base (not base tip) is used
        run_git(repo.path(), &["checkout", &base_branch]);
        std::fs::write(repo.path().join("src/base_only.ts"), "export const b = 1;\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "feat: base advance"]);
        run_git(repo.path(), &["checkout", "feature/test"]);
        // Unstaged working-tree change on top of branch commit
        std::fs::write(repo.path().join("src/wip.ts"), "export const w = 1;\n").unwrap();

        let scanned = scan_repo(repo.path(), &[]).unwrap();
        let spec_open = format!("{base_branch}...");
        let b1 = git::load_diff_baseline(repo.path(), &spec_open, &scanned, &[]).unwrap();
        assert!(b1.changed_files.contains("src/a.ts"));
        assert!(b1.changed_files.contains("src/wip.ts"));
        assert_eq!(b1.base_line_counts.get("src/a.ts"), Some(&2));
        assert!(!b1.deleted_files.contains("src/base_only.ts"));

        let spec_head = format!("{base_branch}...HEAD");
        let b2 = git::load_diff_baseline(repo.path(), &spec_head, &scanned, &[]).unwrap();
        assert_eq!(b1.changed_files, b2.changed_files);

        let bad_rhs = format!("{base_branch}...{base_branch}");
        let err = git::load_diff_baseline(repo.path(), &bad_rhs, &scanned, &[]);
        assert!(matches!(err, Err(AppError::Git(_))));
    }

    #[test]
    fn subdir_root_strips_git_prefix_for_history_and_diff_without_losing_commits() {
        let repo = init_temp_git_repo();
        let web_dir = repo.path().join("packages/web");
        let other_dir = repo.path().join("packages/other");
        std::fs::create_dir_all(web_dir.join("src")).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();
        std::fs::write(web_dir.join("src/app.ts"), "l1\nl2\n").unwrap();
        std::fs::write(web_dir.join("src/drop.ts"), "x\n").unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "feat: init web"]);

        // Add unrelated commits in packages/other that would exhaust max_commits=2 without `-- .`
        for i in 0..3 {
            std::fs::write(other_dir.join("noise.ts"), format!("export const n = {i};\n")).unwrap();
            run_git(repo.path(), &["add", "."]);
            run_git(repo.path(), &["commit", "-m", &format!("chore: other {i}")]);
        }

        // Modify, delete, and add untracked inside packages/web; also delete outside packages/web
        std::fs::write(web_dir.join("src/app.ts"), "l1\nl2\nl3\n").unwrap();
        std::fs::remove_file(web_dir.join("src/drop.ts")).unwrap();
        std::fs::write(web_dir.join("src/new.ts"), "export const n = 1;\n").unwrap();
        std::fs::remove_file(other_dir.join("noise.ts")).unwrap();

        let hist = git::load_git_history(&web_dir, 14, 2);
        assert!(hist.is_git_repo && hist.has_commits);
        assert_eq!(hist.commits.len(), 1);
        let hist_paths: Vec<&str> = hist.commits[0].files.iter().map(|(p, _, _)| p.as_str()).collect();
        assert!(hist_paths.contains(&"src/app.ts"), "got {hist_paths:?}");
        assert!(!hist_paths.iter().any(|p| p.starts_with("packages/")));

        let scanned = scan_repo(&web_dir, &[]).unwrap();
        let baseline = git::load_diff_baseline(&web_dir, "HEAD", &scanned, &[]).unwrap();
        assert!(baseline.changed_files.contains("src/app.ts"));
        assert!(baseline.changed_files.contains("src/new.ts"));
        assert!(baseline.deleted_files.contains("src/drop.ts"));
        assert!(!baseline.deleted_files.iter().any(|p| p.contains("other")));
        assert_eq!(baseline.base_line_counts.get("src/app.ts"), Some(&2));
        assert!(baseline.is_line_changed("src/app.ts", 3));
    }
}
