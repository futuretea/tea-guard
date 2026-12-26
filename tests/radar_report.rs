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
fn report_keeps_entrypoints_modules_and_query_ignores_after_parsing() {
    let repo = TempDir::new().unwrap();
    let root = repo.path();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        root.join("tea-guard.yaml"),
        r#"version: 1
pattern:
  rules:
    - id: call
      language: typescript
      query: '(call_expression) @call'
      message: Unexpected call
"#,
    )
    .unwrap();
    fs::write(root.join("launch.go"), "package main\nfunc main() {}\n").unwrap();
    fs::write(root.join("lib.rs"), "mod child;\n").unwrap();
    fs::write(root.join("child.rs"), "pub const VALUE: i32 = 1;\n").unwrap();
    fs::write(root.join("unused.rs"), "pub const UNUSED: i32 = 2;\n").unwrap();
    fs::write(
        root.join("live.ts"),
        "work(); // tea-guard:ignore pattern/call -- intentional\n",
    )
    .unwrap();
    fs::write(
        root.join("stale.ts"),
        "const s = 'work()'; // tea-guard:ignore pattern/call -- obsolete\n",
    )
    .unwrap();

    let out = common::run_cli(root, cfg_dir.path(), &["report", "--format", "json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ignore_count"], 2);
    let stale = report["stale_ignores"].as_array().unwrap();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0]["file"], "stale.ts");
    let orphans = report["orphan_files"].as_array().unwrap();
    assert!(orphans.iter().any(|o| o["file"] == "unused.rs"));
    assert!(!orphans.iter().any(|o| o["file"] == "launch.go" || o["file"] == "child.rs"));
}

#[cfg(unix)]
#[test]
fn report_matches_ignores_across_snapshots_with_the_same_normalized_path() {
    let repo = TempDir::new().unwrap();
    let root = repo.path();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        root.join("tea-guard.yaml"),
        "version: 1\npattern:\n  rules:\n    - id: bad\n      paths: ['src/**']\n      regex: '^BAD$'\n      message: unexpected match\n",
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.ini"), "ok=1 # tea-guard:ignore pattern/bad -- intentional\n").unwrap();
    fs::write(root.join(r"src\a.ini"), "BAD\n").unwrap();

    let out = common::run_cli(root, cfg_dir.path(), &["report", "--format", "json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ignore_count"], 1);
    assert_eq!(report["stale_ignores"], serde_json::json!([]));
}

#[test]
fn invalid_query_fails_check_but_report_still_matches_other_engines() {
    let repo = TempDir::new().unwrap();
    let root = repo.path();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        root.join("tea-guard.yaml"),
        r#"version: 1
size:
  max_file_lines: 2
pattern:
  rules:
    - id: call
      language: typescript
      query: '(bad_node_name) @call'
      message: Unexpected call
"#,
    )
    .unwrap();
    fs::write(
        root.join("a.ts"),
        "// tea-guard:ignore size/file-lines -- long file\nwork(); // tea-guard:ignore pattern/call -- intentional\nother();\n",
    )
    .unwrap();

    let check = common::run_cli(root, cfg_dir.path(), &["check", "--all"]);
    assert_eq!(check.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&check.stderr).contains("invalid tree-sitter query"));
    let out = common::run_cli(root, cfg_dir.path(), &["report", "--format", "json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ignore_count"], 2);
    let stale = report["stale_ignores"].as_array().unwrap();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0]["rule_id"], "pattern/call");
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
