mod common;

use common::{git_commit_all, init_git_repo, run_cli, run_git};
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

#[test]
fn ts_monorepo_workspace_exports_enforce_layers_forbid_and_clear_orphans() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - 'packages/*'\n  - 'apps/*'\n",
    );
    write(
        repo.path(),
        "packages/core/package.json",
        r#"{
  "name": "@acme/core",
  "exports": {
    ".": { "types": "./src/index.ts", "default": "./dist/index.js" },
    "./types": "./src/types.ts"
  }
}"#,
    );
    write(repo.path(), "packages/core/src/index.ts", "export const initStore = () => 1;\n");
    write(repo.path(), "packages/core/src/types.ts", "export type Issue = { id: string };\n");

    write(
        repo.path(),
        "packages/ui/package.json",
        r#"{
  "name": "@acme/ui",
  "exports": {
    "./components/*": "./src/components/*.tsx"
  }
}"#,
    );
    write(
        repo.path(),
        "packages/ui/src/components/button.tsx",
        "import { initStore } from '@acme/core';\nexport const Button = () => initStore();\n",
    );
    write(
        repo.path(),
        "packages/ui/src/components/unused.tsx",
        "export const Unused = () => null;\n",
    );

    write(
        repo.path(),
        "apps/web/package.json",
        r#"{ "name": "@acme/web" }"#,
    );
    write(
        repo.path(),
        "apps/web/src/main.ts",
        "import { Button } from '@acme/ui/components/button';\nimport type { Issue } from '@acme/core/types';\nexport const run = (i: Issue) => Button() + i.id.length;\n",
    );

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  layer_stacks:
    - name: workspace-layers
      layers:
        - name: core
          paths: ["packages/core/**"]
          can_import: ["core"]
        - name: ui
          paths: ["packages/ui/**"]
          can_import: ["ui"]
        - name: web
          paths: ["apps/web/**"]
  forbid_imports:
    - name: web-no-core-barrel
      from: ["apps/web/**"]
      to: ["@acme/core"]
      ignore_type_only: true
"#,
    );
    git_commit_all(repo.path(), "init monorepo");

    // 1. Check catches ui -> core layer violation via workspace package.json#exports,
    //    while allowing apps/web's type-only import of @acme/core/types.
    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["rule_id"] == "graph/layer/workspace-layers"
            && d["file"] == "packages/ui/src/components/button.tsx"),
        "expected workspace layer violation: {diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["rule_id"] == "graph/forbid/web-no-core-barrel"),
        "type-only @acme/core/types import should be allowed: {diags:#?}"
    );

    // 2. Report sees button.tsx and types.ts as referenced (not orphans), while unused.tsx is an orphan.
    let rep_out = run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep_out.status.code(), Some(0));
    let radar: Value = serde_json::from_slice(&rep_out.stdout).unwrap();
    let orphans: Vec<&str> = radar["orphan_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["file"].as_str())
        .collect();
    assert!(orphans.contains(&"packages/ui/src/components/unused.tsx"), "orphans: {orphans:?}");
    assert!(!orphans.contains(&"packages/ui/src/components/button.tsx"), "orphans: {orphans:?}");
    assert!(!orphans.contains(&"packages/core/src/types.ts"), "orphans: {orphans:?}");
}

#[test]
fn sql_cross_branch_migration_version_collision_detected_via_merge_base_diff() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
sql:
  dialect: postgresql
  paths: ["migrations/*.up.sql"]
  forbid_duplicate_migration_versions: true
  min_version: "10"
"#,
    );
    write(repo.path(), "migrations/001_legacy_a.up.sql", "CREATE TABLE a (id INT PRIMARY KEY);\n");
    write(repo.path(), "migrations/001_legacy_b.up.sql", "CREATE TABLE b (id INT PRIMARY KEY);\n");
    write(repo.path(), "migrations/010_init.up.sql", "CREATE TABLE items (id INT PRIMARY KEY);\n");
    git_commit_all(repo.path(), "base migrations");

    // Record default branch name, branch feature off it, then advance base with 011_base.up.sql.
    run_git(repo.path(), &["branch", "base-main"]);
    run_git(repo.path(), &["checkout", "-b", "feature-pr"]);
    write(
        repo.path(),
        "migrations/011_feature.up.sql",
        "ALTER TABLE items ADD COLUMN f TEXT;\n",
    );
    git_commit_all(repo.path(), "feature adds 011");

    run_git(repo.path(), &["checkout", "base-main"]);
    write(
        repo.path(),
        "migrations/011_main_other.up.sql",
        "ALTER TABLE items ADD COLUMN m TEXT;\n",
    );
    git_commit_all(repo.path(), "main adds 011");

    run_git(repo.path(), &["checkout", "feature-pr"]);

    // Local checkout has only 011_feature.up.sql, yet --diff base-main... detects collision with base-main tip.
    let out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--diff", "base-main...", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "legacy 001 duplicates below min_version must be ignored: {diags:#?}");
    assert_eq!(diags[0]["rule_id"], "sql/duplicate-migration-version");
    assert_eq!(diags[0]["file"], "migrations/011_feature.up.sql");
    assert!(
        diags[0]["message"].as_str().unwrap().contains("011_main_other.up.sql"),
        "{diags:#?}"
    );
    assert!(
        diags[0]["hint"].as_str().unwrap().contains("12"),
        "expected next suggested version 12 in hint: {diags:#?}"
    );
}

#[test]
fn sql_pg_online_guards_min_version_down_pairing_cascade_update_and_locks() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
sql:
  dialect: postgresql
  paths: ["migrations/*.sql"]
  exclude: ["migrations/*.down.sql"]
  min_version: "100"
  implicit_transaction: true
  check_transaction_safety: true
  require_concurrent_index: true
  require_concurrent_drop_index: true
  require_single_statement_concurrent_index: true
  require_lock_timeout: true
  require_statement_timeout: true
  max_altered_tables_per_migration: 1
  require_down_migration: true
  forbid_cascade_update: true
"#,
    );

    // Historical migration < 100: creates tables/indexes without lock_timeout, missing down — suppressed by min_version,
    // yet still replayed into SchemaCatalog so later migrations see existing tables & indexes.
    write(
        repo.path(),
        "migrations/050_legacy.up.sql",
        concat!(
            "CREATE TABLE users (id BIGINT PRIMARY KEY);\n",
            "CREATE TABLE orders (id BIGINT PRIMARY KEY, user_id BIGINT REFERENCES users(id) ON UPDATE CASCADE);\n",
            "CREATE INDEX idx_orders_user ON orders (user_id);\n",
        ),
    );

    // Clean migration >= 100 with implicit-tx SET LOCAL timeouts and paired down file.
    write(
        repo.path(),
        "migrations/100_good_alter.up.sql",
        concat!(
            "SET LOCAL lock_timeout = '2s';\n",
            "SET LOCAL statement_timeout = '10s';\n",
            "ALTER TABLE orders ADD COLUMN note TEXT;\n",
        ),
    );
    write(
        repo.path(),
        "migrations/100_good_alter.down.sql",
        "ALTER TABLE orders DROP COLUMN IF EXISTS note;\n",
    );

    // Clean single-statement DROP INDEX CONCURRENTLY migration (verifies sqlparser preprocessing).
    write(
        repo.path(),
        "migrations/101_drop_idx_ok.up.sql",
        "DROP INDEX CONCURRENTLY IF EXISTS idx_orders_user;\n",
    );
    write(
        repo.path(),
        "migrations/101_drop_idx_ok.down.sql",
        "CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_orders_user ON orders (user_id);\n",
    );

    // Violating migrations >= 100:
    // 102: multi-table ALTER + missing statement_timeout + missing down migration
    write(
        repo.path(),
        "migrations/102_multi_alter.up.sql",
        concat!(
            "SET LOCAL lock_timeout = '2s';\n",
            "ALTER TABLE orders ADD COLUMN a TEXT;\n",
            "ALTER TABLE users ADD COLUMN b TEXT;\n",
        ),
    );
    // 103: non-concurrent DROP INDEX + multi-statement CONCURRENTLY + ON UPDATE CASCADE
    write(
        repo.path(),
        "migrations/103_bad_ops.up.sql",
        concat!(
            "DROP INDEX IF EXISTS idx_other;\n",
            "CREATE INDEX CONCURRENTLY idx_orders_a ON orders (a);\n",
            "CREATE TABLE child (id BIGINT PRIMARY KEY, order_id BIGINT REFERENCES orders(id) ON UPDATE CASCADE);\n",
        ),
    );
    write(repo.path(), "migrations/103_bad_ops.down.sql", "DROP TABLE IF EXISTS child;\n");
    // 104: DROP INDEX CONCURRENTLY inside explicit BEGIN..COMMIT
    write(
        repo.path(),
        "migrations/104_drop_in_tx.up.sql",
        "BEGIN;\nDROP INDEX CONCURRENTLY IF EXISTS idx_orders_a;\nCOMMIT;\n",
    );
    write(repo.path(), "migrations/104_drop_in_tx.down.sql", "SELECT 1;\n");

    git_commit_all(repo.path(), "init sql fixtures");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    let hits: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (d["file"].as_str().unwrap(), d["rule_id"].as_str().unwrap()))
        .collect();

    assert!(
        !hits.iter().any(|(f, _)| *f == "migrations/050_legacy.up.sql"
            || *f == "migrations/100_good_alter.up.sql"
            || *f == "migrations/101_drop_idx_ok.up.sql"),
        "clean/legacy files should have zero diagnostics: {hits:#?}"
    );
    assert!(hits.contains(&("migrations/102_multi_alter.up.sql", "sql/missing-down-migration")), "{hits:#?}");
    assert!(hits.contains(&("migrations/102_multi_alter.up.sql", "sql/missing-statement-timeout")), "{hits:#?}");
    assert!(hits.contains(&("migrations/102_multi_alter.up.sql", "sql/multi-table-alter")), "{hits:#?}");
    assert!(hits.contains(&("migrations/103_bad_ops.up.sql", "sql/non-concurrent-drop-index")), "{hits:#?}");
    assert!(hits.contains(&("migrations/103_bad_ops.up.sql", "sql/concurrent-not-single-statement")), "{hits:#?}");
    assert!(hits.contains(&("migrations/103_bad_ops.up.sql", "sql/cascade-update")), "{hits:#?}");
    assert!(hits.contains(&("migrations/104_drop_in_tx.up.sql", "sql/concurrent-in-transaction")), "{hits:#?}");

    // Verify locked monotonicity blocks raising min_version or relaxing max_altered_tables_per_migration.
    write(
        repo.path(),
        "base-guard.yaml",
        r#"version: 1
locked:
  rules: ["sql"]
sql:
  dialect: postgresql
  paths: ["migrations/*.up.sql"]
  min_version: "100"
  max_altered_tables_per_migration: 1
"#,
    );
    write(
        repo.path(),
        "child-bad-min.yaml",
        r#"version: 1
extends: ["base-guard.yaml"]
sql:
  min_version: "200"
"#,
    );
    let lock_out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["--config", "child-bad-min.yaml", "check", "--all"],
    );
    assert_eq!(lock_out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&lock_out.stderr).contains("min_version"),
        "{}",
        String::from_utf8_lossy(&lock_out.stderr)
    );
}

#[test]
fn docs_engine_checks_markdown_links_and_blocks_local_path_leaks_end_to_end() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
docs:
  paths: ["README.md", "docs/**/*.md"]
"#,
    );
    write(repo.path(), "docs/ok.md", "# OK\n");
    write(
        repo.path(),
        "README.md",
        concat!(
            "Valid: [ok](docs/ok.md#top), [web](/pricing), [ext](https://example.com).\n",
            "Broken: [missing](docs/missing.md) and [leak](file:///Users/alice/shot.png).\n",
        ),
    );
    git_commit_all(repo.path(), "init docs");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    let rules: Vec<&str> = diags.iter().map(|d| d["rule_id"].as_str().unwrap()).collect();
    assert_eq!(rules, vec!["docs/broken-path", "docs/local-path-link"], "{diags:#?}");
}

#[test]
fn review_regressions_subdir_collisions_local_dups_down_delete_same_line_drop_and_forbid_globs() {
    // 1. Subdir --root cross-branch collision + local-only duplicate attribution + deleted .down.sql in diff mode.
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    write(
        repo.path(),
        "server/tea-guard.yaml",
        r#"version: 1
sql:
  dialect: postgresql
  paths: ["migrations/*.up.sql"]
  exclude: ["migrations/*.down.sql"]
  forbid_duplicate_migration_versions: true
  require_down_migration: true
  require_concurrent_drop_index: true
"#,
    );
    write(repo.path(), "server/migrations/010_init.up.sql", "CREATE TABLE t (id INT PRIMARY KEY);\n");
    write(repo.path(), "server/migrations/010_init.down.sql", "DROP TABLE t;\n");
    git_commit_all(repo.path(), "init server");

    run_git(repo.path(), &["branch", "base-main"]);
    run_git(repo.path(), &["checkout", "-b", "pr-branch"]);
    // 011 collides with base-main; 012 is local-only duplicate; 010.down.sql deleted; 013 drops 2 indexes on one line.
    write(repo.path(), "server/migrations/011_pr.up.sql", "ALTER TABLE t ADD COLUMN p INT;\n");
    write(repo.path(), "server/migrations/011_pr.down.sql", "SELECT 1;\n");
    write(repo.path(), "server/migrations/012_a.up.sql", "ALTER TABLE t ADD COLUMN a INT;\n");
    write(repo.path(), "server/migrations/012_a.down.sql", "SELECT 1;\n");
    write(repo.path(), "server/migrations/012_b.up.sql", "ALTER TABLE t ADD COLUMN b INT;\n");
    write(repo.path(), "server/migrations/012_b.down.sql", "SELECT 1;\n");
    write(
        repo.path(),
        "server/migrations/013_same_line.up.sql",
        "DROP INDEX CONCURRENTLY idx_a; DROP INDEX idx_b;\n",
    );
    write(repo.path(), "server/migrations/013_same_line.down.sql", "SELECT 1;\n");
    fs::remove_file(repo.path().join("server/migrations/010_init.down.sql")).unwrap();
    git_commit_all(repo.path(), "pr changes");

    run_git(repo.path(), &["checkout", "base-main"]);
    write(repo.path(), "server/migrations/011_main.up.sql", "ALTER TABLE t ADD COLUMN m INT;\n");
    write(repo.path(), "server/migrations/011_main.down.sql", "SELECT 1;\n");
    git_commit_all(repo.path(), "main adds 011");

    run_git(repo.path(), &["checkout", "pr-branch"]);

    let out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["--root", "server", "check", "--diff", "base-main...", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    // P1-1: subdir --root catches cross-branch 011 collision.
    assert!(
        diags.iter().any(|d| d["rule_id"] == "sql/duplicate-migration-version"
            && d["file"] == "migrations/011_pr.up.sql"
            && d["message"].as_str().unwrap().contains("011_main.up.sql")),
        "expected subdir cross-branch collision: {diags:#?}"
    );
    // P1-2: local duplicate 012 only flags 012_b locally, never claims 012_a collides on base-main.
    assert!(
        !diags.iter().any(|d| d["file"] == "migrations/012_a.up.sql"),
        "local duplicate must not be misreported on base-main: {diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "sql/duplicate-migration-version"
            && d["file"] == "migrations/012_b.up.sql"),
        "expected local duplicate on 012_b: {diags:#?}"
    );
    // P2-5: deleting 010_init.down.sql triggers missing-down-migration even in diff mode.
    assert!(
        diags.iter().any(|d| d["rule_id"] == "sql/missing-down-migration"
            && d["file"] == "migrations/010_init.up.sql"),
        "expected missing-down-migration for deleted down file: {diags:#?}"
    );
    // P2-7: same-line DROP INDEX CONCURRENTLY + non-concurrent DROP INDEX catches idx_b.
    assert!(
        diags.iter().any(|d| d["rule_id"] == "sql/non-concurrent-drop-index"
            && d["file"] == "migrations/013_same_line.up.sql"
            && d["message"].as_str().unwrap().contains("idx_b")),
        "expected non-concurrent drop index on idx_b: {diags:#?}"
    );

    // 2. P1-4 + P2-8: @scope/** & unscoped globs in forbid_imports + runtime exports prioritized over .d.ts.
    let ws = init_git_repo();
    write(ws.path(), "pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n  - 'apps/*'\n");
    write(
        ws.path(),
        "packages/core/package.json",
        r#"{ "name": "@acme/core", "exports": { ".": { "types": "./src/index.d.ts", "import": "./src/index.ts" } } }"#,
    );
    write(ws.path(), "packages/core/src/index.d.ts", "export declare const x: number;\n");
    write(ws.path(), "packages/core/src/index.ts", "export const x = 1;\n");
    write(
        ws.path(),
        "packages/helper/package.json",
        r#"{ "name": "internal-helper", "exports": { ".": "./src/index.ts" } }"#,
    );
    write(ws.path(), "packages/helper/src/index.ts", "export const h = 1;\n");
    write(ws.path(), "apps/web/package.json", r#"{ "name": "@acme/web" }"#);
    write(
        ws.path(),
        "apps/web/src/app.ts",
        "import { x } from '@acme/core';\nimport { h } from 'internal-helper';\nexport const v = x + h;\n",
    );
    write(
        ws.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  forbid_imports:
    - name: no-acme-glob
      from: ["apps/**"]
      to: ["@acme/**"]
    - name: no-internal-glob
      from: ["apps/**"]
      to: ["internal-*"]
"#,
    );
    git_commit_all(ws.path(), "init ws");

    let ws_out = run_cli(ws.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(ws_out.status.code(), Some(1));
    let ws_rep: Value = serde_json::from_slice(&ws_out.stdout).unwrap();
    let ws_diags = ws_rep["diagnostics"].as_array().unwrap();
    assert!(
        ws_diags.iter().any(|d| d["rule_id"] == "graph/forbid/no-acme-glob"),
        "expected @acme/** glob match: {ws_diags:#?}"
    );
    assert!(
        ws_diags.iter().any(|d| d["rule_id"] == "graph/forbid/no-internal-glob"),
        "expected internal-* glob match: {ws_diags:#?}"
    );

    // P2-8: packages/core/src/index.ts (not only .d.ts) is resolved and not reported as an orphan.
    let rad_out = run_cli(ws.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rad_out.status.code(), Some(0));
    let rad: Value = serde_json::from_slice(&rad_out.stdout).unwrap();
    let orphans: Vec<&str> = rad["orphan_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["file"].as_str())
        .collect();
    assert!(!orphans.contains(&"packages/core/src/index.ts"), "orphans: {orphans:?}");
}
