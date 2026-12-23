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

#[test]
fn governance_stale_ignore_and_stale_override_gates_and_locked_monotonicity() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
locked:
  rules:
    - "meta/stale-ignore"
    - "meta/stale-override"
governance:
  on_stale_ignore: error
  on_stale_override: error
co_change:
  - id: sync-doc
    when: ["src/a.ts"]
    require: ["README.md"]
    message: "sync"
size:
  enabled: true
  max_file_lines: 50
  overrides:
    - paths: ["src/small/**"]
      max_file_lines: 200
"#,
    );
    write(repo.path(), "tea-guard.yaml", "version: 1\nextends: [base.yaml]\n");
    write(
        repo.path(),
        "src/clean/stale.ts",
        "// tea-guard:ignore pattern/no-empty-catch -- no longer needed\nexport const ok = 1;\n",
    );
    write(
        repo.path(),
        "src/other/active.ts",
        concat!(
            "// tea-guard:ignore co-change/sync-doc -- active diff-only rule\n",
            "export function f() {\n",
            "  // tea-guard:ignore pattern/no-empty-catch -- still active\n",
            "  try { work(); } catch (e) {}\n",
            "}\n",
        ),
    );
    write(repo.path(), "src/small/tiny.ts", "export const x = 1;\n");
    write(repo.path(), "README.md", "# Demo\n");
    git_commit_all(repo.path(), "init");

    // 1. --diff HEAD must NOT trigger stale-ignore or stale-override on untouched files.
    let diff_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(diff_out.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&diff_out.stdout));

    // 2. --all flags stale ignore in src/clean/stale.ts AND stale override src/small/**,
    //    while NOT flagging active inline ignore or co-change/* ignore in src/other/active.ts.
    let all_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(all_out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&all_out.stderr));
    let rep: Value = serde_json::from_slice(&all_out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["rule_id"] == "meta/stale-ignore" && d["file"] == "src/clean/stale.ts"),
        "{diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["rule_id"] == "meta/stale-ignore" && d["file"] == "src/other/active.ts"),
        "active & co-change ignores must not be marked stale: {diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "meta/stale-override"),
        "{diags:#?}"
    );

    // 3. --all --scope src/other/** excludes out-of-scope stale-ignore from src/clean/stale.ts.
    let scoped = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--scope", "src/other/**", "--format", "json"],
    );
    let scoped_rep: Value = serde_json::from_slice(&scoped.stdout).unwrap();
    let scoped_diags = scoped_rep["diagnostics"].as_array().unwrap();
    assert!(
        !scoped_diags.iter().any(|d| d["rule_id"] == "meta/stale-ignore"),
        "out-of-scope stale ignore should be filtered: {scoped_diags:#?}"
    );

    // 4. Child config attempting to weaken locked on_stale_ignore/on_stale_override exits 2.
    write(
        repo.path(),
        "bad-weaken.yaml",
        "version: 1\nextends: [base.yaml]\ngovernance:\n  on_stale_ignore: warn\n",
    );
    let bad = run_cli(repo.path(), cfg_dir.path(), &["--config", "bad-weaken.yaml", "check", "--all"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("governance.on_stale_ignore"),
        "stderr: {}",
        String::from_utf8_lossy(&bad.stderr)
    );
}

#[test]
fn docs_coverage_extracts_with_comment_masking_allowlist_and_locks() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
locked:
  rules:
    - "docs/coverage"
docs:
  coverage:
    - name: env-vars
      from: ["server/**/*.go"]
      exclude: ["**/*_test.go"]
      extract: 'os\.Getenv\("(APP_[A-Z0-9_]+)"\)'
      require_in:
        - paths: [".env.example"]
          pattern: "(?m)^{symbol}="
        - paths: ["docker-compose.yml"]
          pattern: "(?m)^\\s*{symbol}:"
      allowlist: ["APP_DEBUG", "APP_UNUSED_ALLOW"]
"#,
    );
    write(repo.path(), "tea-guard.yaml", "version: 1\nextends: [base.yaml]\n");
    write(
        repo.path(),
        "server/config.go",
        concat!(
            "package server\n",
            "import \"os\"\n",
            "func Load() {\n",
            "    // os.Getenv(\"APP_COMMENTED_OUT\")\n",
            "    _ = os.Getenv(\"APP_PORT\")\n",
            "    _ = os.Getenv(\"APP_SECRET\")\n",
            "    _ = os.Getenv(\"APP_DEBUG\")\n",
            "}\n",
        ),
    );
    write(repo.path(), ".env.example", "APP_PORT=8080\n");
    write(repo.path(), "docker-compose.yml", "environment:\n  APP_PORT: 8080\n  APP_SECRET: dev\n");
    git_commit_all(repo.path(), "init coverage");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 2, "{diags:#?}");
    assert!(
        diags.iter().any(|d| d["rule_id"] == "docs/coverage/env-vars"
            && d["file"] == "server/config.go"
            && d["line"] == 6
            && d["message"].as_str().unwrap().contains("APP_SECRET")
            && d["message"].as_str().unwrap().contains(".env.example")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "docs/coverage-stale-allowlist/env-vars"
            && d["message"].as_str().unwrap().contains("APP_UNUSED_ALLOW")),
        "{diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["message"].as_str().unwrap().contains("APP_COMMENTED_OUT")),
        "commented-out env var must not be extracted: {diags:#?}"
    );

    // Locked docs/coverage blocks child widening allowlist.
    write(
        repo.path(),
        "bad-allow.yaml",
        r#"version: 1
extends: [base.yaml]
docs:
  coverage:
    - name: env-vars
      from: ["server/**/*.go"]
      exclude: ["**/*_test.go"]
      extract: 'os\.Getenv\("(APP_[A-Z0-9_]+)"\)'
      require_in:
        - paths: [".env.example"]
          pattern: "(?m)^{symbol}="
        - paths: ["docker-compose.yml"]
          pattern: "(?m)^\\s*{symbol}:"
      allowlist: ["APP_DEBUG", "APP_UNUSED_ALLOW", "APP_SECRET"]
"#,
    );
    let bad = run_cli(repo.path(), cfg_dir.path(), &["--config", "bad-allow.yaml", "check", "--all"]);
    assert_eq!(bad.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&bad.stderr));

    // Fixing missing env var & pruning stale allowlist passes cleanly.
    write(repo.path(), ".env.example", "APP_PORT=8080\nAPP_SECRET=dev\n");
    write(
        repo.path(),
        "clean.yaml",
        r#"version: 1
docs:
  coverage:
    - name: env-vars
      from: ["server/**/*.go"]
      extract: 'os\.Getenv\("(APP_[A-Z0-9_]+)"\)'
      require_in:
        - paths: [".env.example"]
          pattern: "(?m)^{symbol}="
        - paths: ["docker-compose.yml"]
          pattern: "(?m)^\\s*{symbol}:"
      allowlist: ["APP_DEBUG"]
"#,
    );
    let ok = run_cli(repo.path(), cfg_dir.path(), &["--config", "clean.yaml", "check", "--all", "--format", "json"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));
}

#[test]
fn structure_workspace_deps_js_drift_catalog_scope_and_locks() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - 'packages/*'\n  - 'apps/*'\ncatalog:\n  react: '^19.0.0'\n  zod: '^3.23.0'\n",
    );
    write(repo.path(), "package.json", r#"{ "name": "root", "private": true }"#);
    write(
        repo.path(),
        "packages/ui/package.json",
        r#"{ "name": "@acme/ui", "dependencies": { "react": "catalog:", "lodash": "^4.17.20" } }"#,
    );
    write(
        repo.path(),
        "packages/web/package.json",
        r#"{ "name": "@acme/web", "dependencies": { "react": "^19.0.0", "lodash": "^4.17.21" } }"#,
    );
    write(
        repo.path(),
        "apps/mobile/package.json",
        r#"{ "name": "@acme/mobile", "dependencies": { "react": "^18.2.0" } }"#,
    );
    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
locked:
  rules:
    - "structure/workspace-dep-catalog"
    - "structure/workspace-dep-drift"
structure:
  workspace_deps:
    enabled: true
    exclude_workspaces: ["apps/mobile"]
    allowlist: ["zod"]
"#,
    );
    write(repo.path(), "tea-guard.yaml", "version: 1\nextends: [base.yaml]\n");
    git_commit_all(repo.path(), "init js monorepo");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["rule_id"] == "structure/workspace-dep-catalog"
            && d["message"].as_str().unwrap().contains("'react'")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "structure/workspace-dep-catalog"
            && d["message"].as_str().unwrap().contains("'lodash'")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "structure/workspace-dep-drift"
            && d["message"].as_str().unwrap().contains("'lodash'")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "structure/workspace-dep-stale-allowlist"
            && d["message"].as_str().unwrap().contains("'zod'")),
        "{diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["message"].as_str().unwrap().contains("apps/mobile")),
        "excluded workspace must be ignored: {diags:#?}"
    );

    // --scope packages/ui/** must surface workspace-dep-drift touching packages/ui/package.json.
    let scoped = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--scope", "packages/ui/**", "--format", "json"],
    );
    let scoped_rep: Value = serde_json::from_slice(&scoped.stdout).unwrap();
    assert!(
        scoped_rep["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "structure/workspace-dep-drift"),
        "{scoped_rep:#?}"
    );

    // Locked workspace_deps rejects disabling require_catalog.
    write(
        repo.path(),
        "bad-lock.yaml",
        "version: 1\nextends: [base.yaml]\nstructure:\n  workspace_deps:\n    require_catalog: false\n",
    );
    let bad = run_cli(repo.path(), cfg_dir.path(), &["--config", "bad-lock.yaml", "check", "--all"]);
    assert_eq!(bad.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&bad.stderr));
}

#[test]
fn structure_workspace_deps_cargo_workspace_inheritance_and_drift() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "Cargo.toml",
        r#"[workspace]
members = ["crates/*"]

[workspace.dependencies]
serde = "1.0"
"#,
    );
    write(
        repo.path(),
        "crates/a/Cargo.toml",
        r#"[package]
name = "a"
version = "0.1.0"

[dependencies]
serde = { workspace = true }
anyhow = "1.0"
b = { path = "../b" }
"#,
    );
    write(
        repo.path(),
        "crates/b/Cargo.toml",
        r#"[package]
name = "b"
version = "0.1.0"

[dependencies]
serde = "1.0"
anyhow = "1.0.90"
"#,
    );
    write(
        repo.path(),
        "tea-guard.yaml",
        "version: 1\nstructure:\n  workspace_deps:\n    enabled: true\n",
    );
    git_commit_all(repo.path(), "init cargo workspace");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["rule_id"] == "structure/workspace-dep-catalog"
            && d["message"].as_str().unwrap().contains("'serde'")),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "structure/workspace-dep-drift"
            && d["message"].as_str().unwrap().contains("'anyhow'")),
        "{diags:#?}"
    );

    // Moving anyhow to [workspace.dependencies] and using workspace = true passes.
    write(
        repo.path(),
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.dependencies]\nserde = \"1.0\"\nanyhow = \"1.0.90\"\n",
    );
    write(
        repo.path(),
        "crates/a/Cargo.toml",
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = { workspace = true }\nanyhow = { workspace = true }\nb = { path = \"../b\" }\n",
    );
    write(
        repo.path(),
        "crates/b/Cargo.toml",
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = { workspace = true }\nanyhow = { workspace = true }\n",
    );
    let ok = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));
}

#[test]
fn docs_check_unrendered_bold_catches_cjk_punctuation_close_and_respects_inheritance_and_locks() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "docs/guide.mdx",
        concat!(
            "---\n",
            "title: \"**+**를 frontmatter\"\n",
            "---\n",
            "Click **Save**.\n",
            "Valid **保存**后再继续 and **+** 를.\n",
            "Inline code `**保存？**再继续` is ignored.\n",
            "```\n",
            "**+**를 inside fence\n",
            "```\n",
            "点击**保存？**再继续\n",
            "**+**를 클릭하고\n",
        ),
    );
    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
locked:
  rules:
    - "docs/unrendered-bold"
docs:
  paths: ["docs/**/*.mdx"]
  check_unrendered_bold: true
"#,
    );
    // Child extends base.yaml without mentioning check_unrendered_bold -> MUST inherit true!
    write(
        repo.path(),
        "tea-guard.yaml",
        "version: 1\nextends: [base.yaml]\ndocs:\n  paths: [\"README.md\"]\n",
    );
    write(repo.path(), "README.md", "# Clean\n");
    git_commit_all(repo.path(), "init bold");

    let out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    let lines: Vec<u64> = diags
        .iter()
        .filter(|d| d["rule_id"] == "docs/unrendered-bold")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![10, 11], "{diags:#?}");

    // Child attempting to disable locked check_unrendered_bold exits 2.
    write(
        repo.path(),
        "bad-bold.yaml",
        "version: 1\nextends: [base.yaml]\ndocs:\n  check_unrendered_bold: false\n",
    );
    let bad = run_cli(repo.path(), cfg_dir.path(), &["--config", "bad-bold.yaml", "check", "--all"]);
    assert_eq!(bad.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&bad.stderr));
}
