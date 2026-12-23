mod common;

use common::{git_commit_all, init_git_repo, run_cli};
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn write(dir: &Path, rel: &str, content: &str) {
    let full = dir.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, content).unwrap();
}

fn write_bytes(dir: &Path, rel: &str, bytes: &[u8]) {
    let full = dir.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, bytes).unwrap();
}

#[test]
fn co_change_parameterized_stem_and_multi_segment_dir_pairing() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
co_change:
  - id: docs-locale-sync
    when: ["docs/{**dir}/{stem}.mdx"]
    exclude: ["docs/**/*.zh.mdx"]
    require: ["docs/{**dir}/{stem}.zh.mdx"]
    require_all: true
    message: "English doc changed without updating matching Chinese sibling."
  - id: migration-pair
    when: ["migrations/{stem}.up.sql"]
    require: ["migrations/{stem}.down.sql"]
    message: "Up migration must change together with its matching down migration."
"#,
    );
    write(repo.path(), "docs/intro.mdx", "# Intro\n");
    write(repo.path(), "docs/intro.zh.mdx", "# 简介\n");
    write(repo.path(), "docs/dev/conventions.mdx", "# Conventions\n");
    write(repo.path(), "docs/dev/conventions.zh.mdx", "# 约定\n");
    write(repo.path(), "migrations/001_init.up.sql", "CREATE TABLE a (id INT PRIMARY KEY);\n");
    write(repo.path(), "migrations/001_init.down.sql", "DROP TABLE a;\n");
    git_commit_all(repo.path(), "init");

    // Edit intro.mdx + dev/conventions.mdx, but ONLY update intro.zh.mdx (mismatched sibling must still fail!).
    write(repo.path(), "docs/intro.mdx", "# Intro v2\n");
    write(repo.path(), "docs/intro.zh.mdx", "# 简介 v2\n");
    write(repo.path(), "docs/dev/conventions.mdx", "# Conventions v2\n");
    // Add 002_users.up.sql without 002_users.down.sql (touching 001_init.down.sql must NOT satisfy 002!).
    write(repo.path(), "migrations/002_users.up.sql", "CREATE TABLE u (id INT PRIMARY KEY);\n");
    write(repo.path(), "migrations/001_init.down.sql", "DROP TABLE IF EXISTS a;\n");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 2, "got: {diags:#?}");
    assert!(
        diags.iter().any(|d| d["rule_id"] == "co-change/docs-locale-sync"
            && d["file"] == "docs/dev/conventions.mdx"
            && d["message"].as_str().unwrap().contains("docs/dev/conventions.zh.mdx")),
        "expected exact missing locale sibling: {diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "co-change/migration-pair"
            && d["file"] == "migrations/002_users.up.sql"
            && d["message"].as_str().unwrap().contains("migrations/002_users.down.sql")),
        "expected exact missing down migration: {diags:#?}"
    );

    // Syncing exact counterparts clears all errors.
    write(repo.path(), "docs/dev/conventions.zh.mdx", "# 约定 v2\n");
    write(repo.path(), "migrations/002_users.down.sql", "DROP TABLE IF EXISTS u;\n");
    let ok = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));

    // Invalid config referencing undefined placeholder in require exits 2.
    write(
        repo.path(),
        "bad-co-change.yaml",
        r#"version: 1
co_change:
  - id: bad
    when: ["docs/{stem}.mdx"]
    require: ["docs/{missing_var}.zh.mdx"]
    message: "bad"
"#,
    );
    let bad = run_cli(repo.path(), cfg_dir.path(), &["--config", "bad-co-change.yaml", "check"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn radar_catches_dead_islands_and_graph_no_unreachable_enforces_scoped_reachability() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - 'packages/*'\n  - 'apps/*'\n",
    );
    write(
        repo.path(),
        "packages/ui/package.json",
        r#"{ "name": "@acme/ui", "exports": { "./components/*": "./components/*.tsx" } }"#,
    );
    // Live component reached from apps/web
    write(repo.path(), "packages/ui/components/button.tsx", "export const Button = () => 1;\n");
    // Dead island: dead-a <-> dead-b mutually import each other, nothing outside reaches them
    write(
        repo.path(),
        "packages/ui/components/dead-a.tsx",
        "import { DeadB } from './dead-b';\nexport const DeadA = () => DeadB();\n",
    );
    write(
        repo.path(),
        "packages/ui/components/dead-b.tsx",
        "import { DeadA } from './dead-a';\nexport const DeadB = () => DeadA();\n",
    );
    // Test-only component: imported only by its own test file
    write(repo.path(), "packages/ui/components/test-only.tsx", "export const TestOnly = () => 2;\n");
    write(
        repo.path(),
        "packages/ui/components/test-only.test.tsx",
        "import { TestOnly } from './test-only';\nexport const t = TestOnly();\n",
    );
    // Explicit public entrypoint inside scope
    write(repo.path(), "packages/ui/components/public-entry.tsx", "export const Entry = () => 3;\n");
    write(repo.path(), "apps/web/package.json", r#"{ "name": "@acme/web" }"#);
    write(
        repo.path(),
        "apps/web/src/main.ts",
        "import { Button } from '@acme/ui/components/button';\nexport const app = Button();\n",
    );
    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  no_unreachable:
    - name: ui-components-reachable
      scope: ["packages/ui/components/**"]
      entrypoints: ["packages/ui/components/public-entry.tsx"]
"#,
    );
    git_commit_all(repo.path(), "init ui reachability");

    // 1. Check blocks dead-a, dead-b, and test-only, while allowing button and public-entry.
    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    let unreach_files: Vec<&str> = diags
        .iter()
        .filter(|d| d["rule_id"] == "graph/no-unreachable/ui-components-reachable")
        .map(|d| d["file"].as_str().unwrap())
        .collect();
    assert_eq!(
        unreach_files,
        vec![
            "packages/ui/components/dead-a.tsx",
            "packages/ui/components/dead-b.tsx",
            "packages/ui/components/test-only.tsx",
        ],
        "got: {diags:#?}"
    );

    // 2. Radar report detects dead-a and dead-b as dead-island orphans (even though each has in-degree 1!).
    let rep_out = run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep_out.status.code(), Some(0));
    let radar: Value = serde_json::from_slice(&rep_out.stdout).unwrap();
    let orphans: Vec<&str> = radar["orphan_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["file"].as_str())
        .collect();
    assert!(orphans.contains(&"packages/ui/components/dead-a.tsx"), "orphans: {orphans:?}");
    assert!(orphans.contains(&"packages/ui/components/dead-b.tsx"), "orphans: {orphans:?}");
    assert!(!orphans.contains(&"packages/ui/components/button.tsx"), "orphans: {orphans:?}");
}

#[test]
fn size_asset_budgets_enforce_diff_ratchet_and_allow_recompressing_downward() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
size:
  asset_budgets:
    - name: bitmaps
      paths: ["assets/**/*.{png,webp}"]
      warn_bytes: 512
      max_bytes: 1024
"#,
    );
    // Commit one legacy oversized binary PNG (2000 bytes with NUL bytes so scan_repo skips it as binary)
    let mut legacy = vec![0u8; 2000];
    legacy[0..4].copy_from_slice(b"\x89PNG");
    write_bytes(repo.path(), "assets/legacy.png", &legacy);
    git_commit_all(repo.path(), "init assets");

    // 1. --all flags legacy.png (> 1024 bytes).
    let all_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(all_out.status.code(), Some(1));
    let all_rep: Value = serde_json::from_slice(&all_out.stdout).unwrap();
    assert!(
        all_rep["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "size/asset-budget/bitmaps" && d["file"] == "assets/legacy.png"),
        "{all_rep:#?}"
    );

    // 2. --diff HEAD: shrinking legacy.png from 2000 -> 1500 bytes (still > 1024) MUST PASS!
    let mut shrunk = vec![0u8; 1500];
    shrunk[0..4].copy_from_slice(b"\x89PNG");
    write_bytes(repo.path(), "assets/legacy.png", &shrunk);
    let shrink_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(
        shrink_out.status.code(),
        Some(0),
        "recompressing oversized legacy asset downward must pass: {}",
        String::from_utf8_lossy(&shrink_out.stdout)
    );

    // 3. --diff HEAD: growing legacy.png (2000 -> 2500) + adding new oversized webp (1200) + warn webp (700)
    let mut grown = vec![0u8; 2500];
    grown[0..4].copy_from_slice(b"\x89PNG");
    write_bytes(repo.path(), "assets/legacy.png", &grown);
    write_bytes(repo.path(), "assets/new-big.webp", &vec![0u8; 1200]);
    write_bytes(repo.path(), "assets/new-warn.webp", &vec![0u8; 700]);

    let diff_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(diff_out.status.code(), Some(1));
    let diff_rep: Value = serde_json::from_slice(&diff_out.stdout).unwrap();
    let diags = diff_rep["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["file"] == "assets/legacy.png"
            && d["severity"] == "error"
            && d["message"].as_str().unwrap().contains("up from")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["file"] == "assets/new-big.webp"
            && d["severity"] == "error"
            && d["message"].as_str().unwrap().contains("new file")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["file"] == "assets/new-warn.webp" && d["severity"] == "warn"),
        "{diags:#?}"
    );
}

#[test]
fn locked_rules_prefix_blocks_disable_inline_ignore_and_baseline_for_per_rule_ids() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
locked:
  rules:
    - "graph/no-unreachable"
    - "size/asset-budget"
  forbid_inline_ignore: true
  forbid_baseline: true
graph:
  no_unreachable:
    - name: ui-check
      scope: ["src/ui/**"]
size:
  asset_budgets:
    - name: bitmaps
      paths: ["assets/**/*.png"]
      max_bytes: 512
"#,
    );
    write(repo.path(), "src/main.ts", "export const ok = 1;\n");
    write(
        repo.path(),
        "src/ui/dead.ts",
        "// tea-guard:ignore graph/no-unreachable/ui-check -- attempt bypass\nexport const dead = 1;\n",
    );
    write_bytes(repo.path(), "assets/big.png", &vec![0u8; 1024]);

    // 1. Child config attempting to disable per-rule ID must fail with exit code 2 (lock error).
    write(
        repo.path(),
        "child-disable-unreach.yaml",
        "version: 1\nextends: [base.yaml]\ndisable:\n  - \"graph/no-unreachable/ui-check\"\n",
    );
    let r1 = run_cli(repo.path(), cfg_dir.path(), &["--config", "child-disable-unreach.yaml", "check", "--all"]);
    assert_eq!(r1.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&r1.stderr));
    assert!(
        String::from_utf8_lossy(&r1.stderr).contains("cannot disable locked rule"),
        "expected lock error, got: {}",
        String::from_utf8_lossy(&r1.stderr)
    );

    write(
        repo.path(),
        "child-disable-asset.yaml",
        "version: 1\nextends: [base.yaml]\ndisable:\n  - \"size/asset-budget/bitmaps\"\n",
    );
    let r2 = run_cli(repo.path(), cfg_dir.path(), &["--config", "child-disable-asset.yaml", "check", "--all"]);
    assert_eq!(r2.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&r2.stderr));
    assert!(
        String::from_utf8_lossy(&r2.stderr).contains("cannot disable locked rule"),
        "expected lock error, got: {}",
        String::from_utf8_lossy(&r2.stderr)
    );

    // 2. Inline ignore and baseline entries targeting locked per-rule IDs must emit meta/locked-* errors.
    write(
        repo.path(),
        "tea-guard.yaml",
        "version: 1\nextends: [base.yaml]\nbaseline:\n  path: .tea-guard-baseline.json\n",
    );
    write(
        repo.path(),
        ".tea-guard-baseline.json",
        r#"{
  "version": 1,
  "entries": [
    { "rule_id": "size/asset-budget/bitmaps", "file": "assets/big.png", "fingerprint": "tg1:000000000000000000000000" }
  ]
}
"#,
    );
    git_commit_all(repo.path(), "init locked");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert!(diags.iter().any(|d| d["rule_id"] == "meta/locked-ignore"), "{diags:#?}");
    assert!(diags.iter().any(|d| d["rule_id"] == "meta/locked-baseline"), "{diags:#?}");
    assert!(diags.iter().any(|d| d["rule_id"] == "graph/no-unreachable/ui-check"), "{diags:#?}");
    assert!(diags.iter().any(|d| d["rule_id"] == "size/asset-budget/bitmaps"), "{diags:#?}");
}

#[test]
fn asset_budget_baseline_files_mode_empty_rule_and_type_change() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
baseline:
  path: .tea-guard-baseline.json
  fail_on_stale: true
governance:
  on_empty_rule: error
size:
  asset_budgets:
    - name: bitmaps
      paths: ["assets/**/*.png"]
      max_bytes: 512
    - name: unused-fonts
      paths: ["assets/**/*.woff2"]
      max_bytes: 512
"#,
    );
    write_bytes(repo.path(), "assets/legacy.png", &vec![0u8; 1024]);
    write(repo.path(), "src/app.ts", "export const a = 1;\n");
    git_commit_all(repo.path(), "init");

    // 1. Report surfaces unused asset budget in zombie_rules and check emits meta/empty-rule-match.
    let rep_out = run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep_out.status.code(), Some(0));
    let radar: Value = serde_json::from_slice(&rep_out.stdout).unwrap();
    assert!(
        radar["zombie_rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["rule_id"] == "size/asset-budget/unused-fonts"),
        "{radar:#?}"
    );

    // Add a small woff2 so empty-rule-match clears, then test baseline + --files + type-change.
    write_bytes(repo.path(), "assets/ok.woff2", &[0u8; 64]);
    git_commit_all(repo.path(), "add font");

    let wb = run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(wb.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&wb.stderr));
    git_commit_all(repo.path(), "commit baseline");

    // 2. --diff HEAD with untouched baselined binary PNG must NOT falsely emit meta/baseline-stale.
    let diff_ok = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(
        diff_ok.status.code(),
        Some(0),
        "baselined binary file must not be marked stale in diff mode: {}",
        String::from_utf8_lossy(&diff_ok.stdout)
    );

    // 3. --files mode catches an oversized newly added binary PNG without skipping it silently.
    write_bytes(repo.path(), "assets/new-big.png", &vec![0u8; 1024]);
    let files_out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--files", "assets/new-big.png", "--format", "json"],
    );
    assert_eq!(files_out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&files_out.stdout));
    let files_rep: Value = serde_json::from_slice(&files_out.stdout).unwrap();
    assert!(
        files_rep["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "size/asset-budget/bitmaps" && d["file"] == "assets/new-big.png"),
        "{files_rep:#?}"
    );
    fs::remove_file(repo.path().join("assets/new-big.png")).unwrap();

    // 4. Deleting the baselined binary PNG MUST emit meta/baseline-stale in diff mode.
    fs::remove_file(repo.path().join("assets/legacy.png")).unwrap();
    let stale_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(stale_out.status.code(), Some(1));
    let stale_rep: Value = serde_json::from_slice(&stale_out.stdout).unwrap();
    assert!(
        stale_rep["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "meta/baseline-stale"),
        "{stale_rep:#?}"
    );

    // 5. Type change (symlink -> oversized regular file) is caught in --diff HEAD.
    #[cfg(unix)]
    {
        write_bytes(repo.path(), "assets/legacy.png", &vec![0u8; 1024]);
        write_bytes(repo.path(), "assets/tiny.png", &[0u8; 32]);
        std::os::unix::fs::symlink("tiny.png", repo.path().join("assets/link.png")).unwrap();
        git_commit_all(repo.path(), "commit symlink");

        fs::remove_file(repo.path().join("assets/link.png")).unwrap();
        write_bytes(repo.path(), "assets/link.png", &vec![0u8; 1024]);
        let tc_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
        assert_eq!(tc_out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&tc_out.stdout));
        let tc_rep: Value = serde_json::from_slice(&tc_out.stdout).unwrap();
        assert!(
            tc_rep["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["rule_id"] == "size/asset-budget/bitmaps" && d["file"] == "assets/link.png"),
            "{tc_rep:#?}"
        );
    }
}

#[test]
fn co_change_glob_alternations_char_classes_and_literal_brackets() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
co_change:
  - id: alt-glob
    when: ["src/{a,b}/{stem}.ts"]
    require: ["tests/{stem}.test.ts"]
    message: "Missing test"
  - id: char-class
    when: ["sql/[0-9]*_{stem}.up.sql"]
    require: ["sql/[0-9]*_{stem}.down.sql"]
    message: "Missing down sql"
  - id: nextjs-route
    when: ["pages/{**route}/page.tsx"]
    require: ["pages/{**route}/loading.tsx"]
    message: "Missing loading boundary"
  - id: escaped-and-negated
    when: ['routes/\[id\]/{stem}.tsx', 'neg/[!]a]/{stem}.tsx']
    require: ["tests/{stem}.spec.tsx"]
    message: "Missing spec"
"#,
    );
    write(repo.path(), "src/a/foo.ts", "export const a = 1;\n");
    write(repo.path(), "tests/foo.test.ts", "export const t = 1;\n");
    write(repo.path(), "sql/001_init.up.sql", "SELECT 1;\n");
    write(repo.path(), "sql/001_init.down.sql", "SELECT 1;\n");
    write(repo.path(), "pages/issues/[slug]/page.tsx", "export default 1;\n");
    write(repo.path(), "pages/issues/[slug]/loading.tsx", "export default 1;\n");
    git_commit_all(repo.path(), "init");

    write(repo.path(), "src/b/bar.ts", "export const b = 1;\n");
    write(repo.path(), "sql/002_users.up.sql", "SELECT 2;\n");
    write(repo.path(), "pages/issues/[slug]/page.tsx", "export default 2;\n");
    write(repo.path(), "routes/[id]/view.tsx", "export default 3;\n");
    write(repo.path(), "neg/x/neg_ok.tsx", "export default 4;\n");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 5, "{diags:#?}");
    let next_diag = diags.iter().find(|d| d["rule_id"] == "co-change/nextjs-route").unwrap();
    let msg = next_diag["message"].as_str().unwrap();
    assert!(msg.contains("pages/issues/[slug]/loading.tsx"), "unescaped display expected: {msg}");
    assert!(!msg.contains(r"\[slug\]"), "escaped brackets must not leak into message: {msg}");

    // Satisfying all rules (including literal [slug] directory & escaped/negated patterns) passes!
    write(repo.path(), "tests/bar.test.ts", "export const t = 2;\n");
    write(repo.path(), "sql/002_users.down.sql", "SELECT 2;\n");
    write(repo.path(), "pages/issues/[slug]/loading.tsx", "export default 2;\n");
    write(repo.path(), "tests/view.spec.tsx", "export default 3;\n");
    write(repo.path(), "tests/neg_ok.spec.tsx", "export default 4;\n");
    let ok = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));
}

#[test]
fn graph_no_unreachable_excludes_stories_from_roots_and_respects_rust_mods() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  no_unreachable:
    - name: ui-strict
      scope: ["ui/**"]
      exclude: ["**/*.stories.tsx"]
    - name: rust-mods
      scope: ["src/internal/**"]
"#,
    );
    write(repo.path(), "ui/dead.tsx", "export const Dead = () => 1;\n");
    write(
        repo.path(),
        "ui/dead.stories.tsx",
        "import { Dead } from './dead';\nexport const Story = () => Dead();\n",
    );
    write(repo.path(), "src/lib.rs", "mod internal;\npub fn run() { internal::ok(); }\n");
    write(repo.path(), "src/internal/mod.rs", "pub mod helper;\npub fn ok() { helper::go(); }\n");
    write(repo.path(), "src/internal/helper.rs", "pub fn go() {}\n");
    write(repo.path(), "src/internal/orphan.rs", "pub fn unused() {}\n");
    write(repo.path(), "src/internal/dead/mod.rs", "pub mod sub;\npub fn d() { sub::s(); }\n");
    write(repo.path(), "src/internal/dead/sub.rs", "use super::d;\npub fn s() { let _ = d; }\n");
    git_commit_all(repo.path(), "init");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    let files: Vec<&str> = diags.iter().map(|d| d["file"].as_str().unwrap()).collect();
    assert!(files.contains(&"ui/dead.tsx"), "excluded story must NOT keep ui/dead.tsx alive: {diags:#?}");
    assert!(files.contains(&"src/internal/orphan.rs"), "undeclared rust module must be caught: {diags:#?}");
    assert!(files.contains(&"src/internal/dead/mod.rs"), "dead rust subtree root must be caught: {diags:#?}");
    assert!(files.contains(&"src/internal/dead/sub.rs"), "dead rust subtree child must be caught: {diags:#?}");
    assert!(!files.contains(&"src/internal/mod.rs"), "declared mod internal must be reachable: {diags:#?}");
    assert!(!files.contains(&"src/internal/helper.rs"), "declared mod helper must be reachable: {diags:#?}");
}
