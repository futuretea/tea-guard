mod common;

use common::{init_git_repo, run_cli};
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
fn batch3_review_regressions_locks_coverage_masking_bold_catalogs_and_self_test() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    // 1. P0-1 & P0-2: lock symmetry on mask_comments (false -> true blocked) and docs/coverage-stale-allowlist.
    write(
        repo.path(),
        "lock-base.yaml",
        r#"version: 1
locked:
  rules:
    - "docs/coverage"
docs:
  coverage:
    - name: flags
      from: ["src/**/*.rs"]
      extract: '@flag\s+([A-Z_]+)'
      mask_comments: false
      require_in:
        - paths: ["README.md"]
"#,
    );
    write(
        repo.path(),
        "flip-mask.yaml",
        r#"version: 1
extends: [lock-base.yaml]
docs:
  coverage:
    - name: flags
      from: ["src/**/*.rs"]
      extract: '@flag\s+([A-Z_]+)'
      mask_comments: true
      require_in:
        - paths: ["README.md"]
"#,
    );
    write(
        repo.path(),
        "disable-stale-allow.yaml",
        "version: 1\nextends: [lock-base.yaml]\ndisable: [\"docs/coverage-stale-allowlist/flags\"]\n",
    );
    write(repo.path(), "README.md", "# Doc\n");
    write(repo.path(), "src/lib.rs", "// @flag ENABLED\n");
    assert_eq!(
        run_cli(repo.path(), cfg_dir.path(), &["--config", "flip-mask.yaml", "check", "--all"]).status.code(),
        Some(2)
    );
    assert_eq!(
        run_cli(repo.path(), cfg_dir.path(), &["--config", "disable-stale-allow.yaml", "check", "--all"]).status.code(),
        Some(2)
    );

    // 2. P1-3 & P1-4 & P2-10: dead `from` emits meta/empty-rule-match even when require_in matches;
    //    Rust lifetimes (`'a`) do NOT break comment masking; empty require_in does not cascade stale-allowlist.
    write(
        repo.path(),
        "rust-and-empty.yaml",
        r#"version: 1
governance:
  on_empty_rule: error
docs:
  coverage:
    - name: dead-from
      from: ["missing_dir/**/*.rs"]
      extract: 'ENV_([A-Z]+)'
      require_in:
        - paths: ["README.md"]
    - name: rust-env
      from: ["src/env.rs"]
      extract: 'std::env::var\("(APP_[A-Z0-9_]+)"\)'
      require_in:
        - paths: ["README.md"]
    - name: missing-target
      from: ["src/env.rs"]
      extract: 'std::env::var\("(APP_[A-Z0-9_]+)"\)'
      require_in:
        - paths: ["missing_target.md"]
      allowlist: ["APP_LIVE"]
"#,
    );
    write(
        repo.path(),
        "src/env.rs",
        concat!(
            "pub fn load<'a>(k: &'a str) -> &'a str { // it's std::env::var(\"APP_LIFETIME_APOSTROPHE\")\n",
            "    let _q: &'a str = \"'\"; // std::env::var(\"APP_LIFETIME_QUOTE\")\n",
            "    let _ = std::env::var(\"APP_LIVE\");\n",
            "    let _ = r#\"a\\\"b\"#;\n",
            "    let _ = br#\"a\\\"b\"#;\n",
            "    // std::env::var(\"APP_AFTER_RAW_STRING\")\n",
            "    k\n",
            "}\n",
        ),
    );
    write(repo.path(), "README.md", "APP_LIVE\n");
    let out = run_cli(repo.path(), cfg_dir.path(), &["--config", "rust-and-empty.yaml", "check", "--all", "--format", "json"]);
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = rep["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["rule_id"] == "meta/empty-rule-match"
            && d["message"].as_str().unwrap().contains("docs/coverage/dead-from")),
        "dead `from` must emit empty-rule-match: {diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["message"].as_str().unwrap().contains("APP_LIFETIME_APOSTROPHE")
            || d["message"].as_str().unwrap().contains("APP_LIFETIME_QUOTE")
            || d["message"].as_str().unwrap().contains("APP_AFTER_RAW_STRING")),
        "Rust lifetimes and raw strings must not unmask comments: {diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["rule_id"] == "docs/coverage-stale-allowlist/missing-target"),
        "empty require_in target must not cascade stale-allowlist: {diags:#?}"
    );

    // P1-1: disabling `docs/coverage/missing-target` also suppresses `meta/empty-rule-match` on its target[0].
    write(
        repo.path(),
        "disabled-cov.yaml",
        r#"version: 1
governance:
  on_empty_rule: error
disable:
  - "docs/coverage/disabled-rule"
docs:
  coverage:
    - name: disabled-rule
      from: ["missing_dir/**/*.rs"]
      extract: 'ENV_([A-Z]+)'
      require_in:
        - paths: ["missing_target.md"]
"#,
    );
    let dis_ok = run_cli(repo.path(), cfg_dir.path(), &["--config", "disabled-cov.yaml", "check", "--all", "--format", "json"]);
    assert_eq!(dis_ok.status.code(), Some(0), "disabled coverage rule must suppress target empty-rule-match: {}", String::from_utf8_lossy(&dis_ok.stdout));

    // 3. P1-5, P1-6, P2-12, P1-3, P2-3: CommonMark bold edge cases.
    write(
        repo.path(),
        "docs/edge.mdx",
        concat!(
            "---\n",
            "title: ok\n",
            "...\n",
            "Valid **foo *bar*** and (**baz**) and [**link**](url).\n",
            "Matches apps/**/index.ts (**important**) and 2**3 (**bold**).\n",
            "路径 apps/**/a.ts：**说明** 以及 2**3：**说明**。\n",
            "Broken **`pnpm`**运行 here.\n",
            "Broken 使用**`pnpm`**运行 here.\n",
            "Broken ***保存？***再继续 here.\n",
        ),
    );
    write(
        repo.path(),
        "bold-edge.yaml",
        "version: 1\nextends_defaults: false\ndocs:\n  paths: [\"docs/edge.mdx\"]\n  check_unrendered_bold: true\n  ignore_patterns: [\"**\"]\n",
    );
    let b_out = run_cli(repo.path(), cfg_dir.path(), &["--config", "bold-edge.yaml", "check", "--all", "--format", "json"]);
    let b_rep: Value = serde_json::from_slice(&b_out.stdout).unwrap();
    let b_lines: Vec<u64> = b_rep["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["rule_id"] == "docs/unrendered-bold")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(b_lines, vec![7, 8, 9], "{b_rep:#?}");

    // 4. P1-7: pnpm `catalogs.default` resolves `catalog:` and `catalog:default` without false drift.
    write(
        repo.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - 'packages/*'\ncatalogs:\n  default:\n    react: '^19.0.0'\n",
    );
    write(repo.path(), "package.json", r#"{ "name": "root" }"#);
    write(repo.path(), "packages/a/package.json", r#"{ "name": "a", "dependencies": { "react": "catalog:" } }"#);
    write(repo.path(), "packages/b/package.json", r#"{ "name": "b", "dependencies": { "react": "catalog:default" } }"#);
    write(
        repo.path(),
        "cat-default.yaml",
        "version: 1\nextends_defaults: false\nstructure:\n  workspace_deps:\n    enabled: true\n",
    );
    let cat_ok = run_cli(repo.path(), cfg_dir.path(), &["--config", "cat-default.yaml", "check", "--all", "--format", "json"]);
    assert_eq!(cat_ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&cat_ok.stdout));

    // 5. P1-8 & P2-4: `tea-guard test` under `meta/stale-ignore` skips plugin stale-ignore false positives
    //    in `pass/` while still catching genuinely stale ignores in `fail/`.
    write(
        repo.path(),
        "self-test.yaml",
        r#"version: 1
extends_defaults: false
governance:
  on_stale_ignore: error
plugins:
  - id: ext
    argv: ["echo", "ok"]
    protocol: exit-code
pattern:
  presets: ["no-empty-catch"]
"#,
    );
    write(
        repo.path(),
        ".tea-guard/tests/meta/stale-ignore/pass/ok.ts",
        "// tea-guard:ignore plugin/ext -- plugin does not run in tea-guard test\nexport const ok = 1;\n",
    );
    write(
        repo.path(),
        ".tea-guard/tests/meta/stale-ignore/fail/bad.ts",
        "// tea-guard:ignore pattern/no-empty-catch -- obsolete ignore\nexport const ok = 1;\n",
    );
    let st_ok = run_cli(repo.path(), cfg_dir.path(), &["--config", "self-test.yaml", "test", "--format", "json"]);
    assert_eq!(st_ok.status.code(), Some(0), "stdout: {} stderr: {}", String::from_utf8_lossy(&st_ok.stdout), String::from_utf8_lossy(&st_ok.stderr));
}
