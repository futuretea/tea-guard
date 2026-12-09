mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn report_detects_fix_streak_hotspots_zombie_rules_ignores_and_degrades_without_git() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/db")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
pattern:
  rules:
    - id: ghost-rule
      paths: ["nonexistent_dir/**/*.ts"]
      regex: "TODO"
      message: "ghost"
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("src/db/client.ts"),
        "// tea-guard:ignore size/file-lines -- legacy db driver\nexport const v = 1;\n",
    )
    .unwrap();
    common::git_commit_all(repo.path(), "feat: init db");

    for i in 2..=4 {
        fs::write(
            repo.path().join("src/db/client.ts"),
            format!(
                "// tea-guard:ignore size/file-lines -- legacy db driver\nexport const v = {i};\n"
            ),
        )
        .unwrap();
        common::git_commit_all(repo.path(), &format!("fix(db): patch issue {i}"));
    }

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("ALERT radar/fix-streak src/db"), "stdout: {stdout}");
    assert!(stdout.contains("HOTSPOT src/db/client.ts"), "stdout: {stdout}");
    assert!(stdout.contains("ZOMBIE pattern/ghost-rule"), "stdout: {stdout}");
    assert!(stdout.contains("IGNORES total=1"), "stdout: {stdout}");

    // Non-git directory still returns exit 0 and notes skipped Git metrics
    let plain = TempDir::new().unwrap();
    fs::write(plain.path().join("a.ts"), "export const x = 1;\n").unwrap();
    let out_plain = common::run_cli(plain.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(out_plain.status.code(), Some(0));
    let stdout_plain = String::from_utf8_lossy(&out_plain.stdout);
    assert!(stdout_plain.contains("WARN radar/git"), "stdout: {stdout_plain}");
}

#[test]
fn report_excludes_lockfiles_and_config_exclude_globs_from_git_metrics() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/app")).unwrap();
    fs::create_dir_all(repo.path().join("generated/api")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nexclude:\n  - \"generated/**\"\n",
    )
    .unwrap();
    fs::write(repo.path().join("src/app/index.ts"), "export const a = 1;\n").unwrap();
    common::git_commit_all(repo.path(), "feat: init");

    for i in 1..=3 {
        fs::write(
            repo.path().join("pnpm-lock.yaml"),
            format!("lockfileVersion: '9.0'\n# line {i}\n{}\n", "x: 1\n".repeat(i * 20)),
        )
        .unwrap();
        fs::write(
            repo.path().join("generated/api/client.ts"),
            format!("export const gen = {i};\n{}\n", "// pad\n".repeat(i * 20)),
        )
        .unwrap();
        common::git_commit_all(repo.path(), &format!("fix(generated): regen {i}"));
    }

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("HOTSPOT src/app/index.ts"), "non-excluded file missing from radar: {stdout}");
    assert!(!stdout.contains("ALERT radar/fix-streak"), "excluded files triggered fix-streak: {stdout}");
    assert!(!stdout.contains("pnpm-lock.yaml"), "lockfile leaked into radar: {stdout}");
    assert!(!stdout.contains("generated/api"), "excluded glob leaked into radar: {stdout}");
}
