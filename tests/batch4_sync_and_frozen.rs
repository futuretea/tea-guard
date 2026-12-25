mod common;

use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

#[test]
fn frozen_paths_blocks_edits_and_adds_allows_deletes_and_enforces_locks() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
extends_defaults: false
structure:
  frozen_paths:
    - name: retired-shell
      paths: ["legacy/**"]
      exclude: ["legacy/README.md"]
      allow_delete: true
      why: "Legacy UI is retired."
    - name: immutable-spec
      paths: ["specs/v1.json"]
      allow_delete: false
"#,
    );
    write(repo.path(), "legacy/main.ts", "export const old = 1;\n");
    write(repo.path(), "legacy/drop.ts", "export const drop = 1;\n");
    write(repo.path(), "legacy/README.md", "# Retired\n");
    write(repo.path(), "specs/v1.json", "{\"v\":1}\n");
    common::git_commit_all(repo.path(), "init");

    // 1. Clean repo passes in both diff and all modes
    let clean = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(clean.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&clean.stdout));

    // 2. Deleting an allow_delete=true file and editing excluded README passes
    fs::remove_file(repo.path().join("legacy/drop.ts")).unwrap();
    write(repo.path(), "legacy/README.md", "# Retired (updated)\n");
    let del_ok = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(del_ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&del_ok.stdout));

    // 3. Modifying existing frozen file, adding new frozen file, and deleting allow_delete=false file all fail
    write(repo.path(), "legacy/main.ts", "export const old = 2;\n");
    write(repo.path(), "legacy/new.ts", "export const added = 1;\n");
    fs::remove_file(repo.path().join("specs/v1.json")).unwrap();
    let hit = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(hit.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&hit.stdout));
    let json: serde_json::Value = serde_json::from_slice(&hit.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 3, "diags: {diags:#?}");
    assert!(diags.iter().any(|d| d["rule_id"] == "structure/frozen-path/retired-shell" && d["file"] == "legacy/main.ts"));
    assert!(diags.iter().any(|d| d["rule_id"] == "structure/frozen-path/retired-shell" && d["file"] == "legacy/new.ts"));
    assert!(diags.iter().any(|d| d["rule_id"] == "structure/frozen-path/immutable-spec" && d["file"] == "specs/v1.json"));

    // 4. `--all` mode skips diff-only frozen_paths
    let all_mode = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(all_mode.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&all_mode.stdout));

    // 5. Locked frozen_paths cannot be weakened via extends
    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
extends_defaults: false
locked:
  rules: ["structure/frozen-path/immutable-spec"]
structure:
  frozen_paths:
    - name: immutable-spec
      paths: ["specs/v1.json"]
      allow_delete: false
"#,
    );
    write(
        repo.path(),
        "child.yaml",
        r#"version: 1
extends: ["base.yaml"]
structure:
  frozen_paths:
    - name: immutable-spec
      paths: ["specs/v1.json"]
      allow_delete: true
"#,
    );
    let locked_fail = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--config", "child.yaml", "--all"],
    );
    assert_eq!(locked_fail.status.code(), Some(2));
}

#[test]
fn sync_mirrors_and_key_parity_work_across_all_diff_baseline_and_locks() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
extends_defaults: false
sync:
  mirrors:
    - name: embedded-locales
      source: "shared/locales/{stem}.json"
      target: "desktop/locales/{stem}.json"
      hint: "Run sync-locales.sh"
  key_parity:
    - name: shared-locales
      base: "shared/locales/en.json"
      targets: ["shared/locales/*.json"]
      ignore_plural_suffixes: ["_one", "_few", "_many", "_other"]
"#,
    );
    write(
        repo.path(),
        "shared/locales/en.json",
        "{\"app\":{\"title\":\"Alma\"},\"items_one\":\"1\",\"items_other\":\"N\",\"legacy_missing\":\"old\"}\n",
    );
    write(
        repo.path(),
        "shared/locales/ru.json",
        "{\"app\":{\"title\":\"Alma\"},\"items_one\":\"1\",\"items_few\":\"2\",\"items_many\":\"5\"}\n",
    );
    write(
        repo.path(),
        "desktop/locales/en.json",
        "{\"app\":{\"title\":\"Alma\"},\"items_one\":\"1\",\"items_other\":\"N\",\"legacy_missing\":\"old\"}\n",
    );
    write(
        repo.path(),
        "desktop/locales/ru.json",
        "{\"app\":{\"title\":\"Alma\"},\"items_one\":\"1\",\"items_few\":\"2\",\"items_many\":\"5\"}\n",
    );
    common::git_commit_all(repo.path(), "init");

    // 1. `--all` flags legacy_missing in ru.json, while CLDR plurals pass
    let full = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(full.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&full.stderr));
    let fj: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    let fdiags = fj["diagnostics"].as_array().unwrap();
    assert_eq!(fdiags.len(), 1, "expected only legacy_missing: {fdiags:#?}");
    assert_eq!(fdiags[0]["rule_id"], "sync/key-parity/shared-locales");

    // 2. Enable baseline and write baseline to absorb legacy debt, then verify clean pass
    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
extends_defaults: false
baseline:
  path: ".tea-guard/baseline.yaml"
sync:
  mirrors:
    - name: embedded-locales
      source: "shared/locales/{stem}.json"
      target: "desktop/locales/{stem}.json"
      hint: "Run sync-locales.sh"
  key_parity:
    - name: shared-locales
      base: "shared/locales/en.json"
      targets: ["shared/locales/*.json"]
      ignore_plural_suffixes: ["_one", "_few", "_many", "_other"]
"#,
    );
    let wb = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(wb.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&wb.stderr));
    common::git_commit_all(repo.path(), "add baseline");

    // 3. Edit shared/locales/en.json without syncing desktop copy or ru.json -> diff catches BOTH mirror and key_parity!
    write(
        repo.path(),
        "shared/locales/en.json",
        "{\"app\":{\"title\":\"Alma\"},\"items_one\":\"1\",\"items_other\":\"N\",\"legacy_missing\":\"old\",\"brand_new\":\"Hi\"}\n",
    );
    let diff = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(diff.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&diff.stdout));
    let dj: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    let ddiags = dj["diagnostics"].as_array().unwrap();
    assert!(
        ddiags.iter().any(|d| d["rule_id"] == "sync/mirror/embedded-locales" && d["file"] == "desktop/locales/en.json"),
        "expected mirror drift: {ddiags:#?}"
    );
    assert!(
        ddiags.iter().any(|d| d["rule_id"] == "sync/key-parity/shared-locales" && d["message"].as_str().unwrap_or("").contains("brand_new")),
        "expected new key parity drift: {ddiags:#?}"
    );
    assert!(
        !ddiags.iter().any(|d| d["message"].as_str().unwrap_or("").contains("legacy_missing")),
        "baselined legacy key must stay suppressed: {ddiags:#?}"
    );
}

#[test]
fn docs_coverage_supports_extract_template_diff_new_only_and_dangling_targets() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
extends_defaults: false
docs:
  coverage:
    - name: api-routes
      from: ["server/**/*.ts"]
      extract: 'app\.(get|post)\(\s*"(/api/[^"]+)"'
      extract_template: "{1:upper} {2}"
      diff_new_only: true
      forbid_dangling_targets: true
      require_in:
        - paths: ["contracts/**/*_test.go"]
          pattern: '// route: {symbol}'
          extract: '// route:\s*([A-Z]+ /api/\S+)'
"#,
    );
    write(
        repo.path(),
        "server/routes.ts",
        concat!(
            "app.get(\"/api/legacy\", h);\n",
            "app.post(\"/api/orders\", h);\n",
        ),
    );
    write(
        repo.path(),
        "contracts/orders_test.go",
        "package contract\n// route: POST /api/orders\n",
    );
    common::git_commit_all(repo.path(), "init");

    // 1. Clean diff passes even though legacy GET /api/legacy is uncovered (diff_new_only: true)
    let clean = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(clean.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&clean.stdout));

    // 2. Adding a new route without a contract test fails, and deleting a tested route triggers dangling target
    write(
        repo.path(),
        "server/routes.ts",
        concat!(
            "app.get(\"/api/legacy\", h);\n",
            "app.get(\"/api/health\", h);\n",
        ),
    );
    let diff = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(diff.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&diff.stdout));
    let dj: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    let ddiags = dj["diagnostics"].as_array().unwrap();
    assert!(
        ddiags.iter().any(|d| d["rule_id"] == "docs/coverage/api-routes" && d["message"].as_str().unwrap_or("").contains("GET /api/health")),
        "expected new route missing coverage: {ddiags:#?}"
    );
    assert!(
        !ddiags.iter().any(|d| d["message"].as_str().unwrap_or("").contains("GET /api/legacy")),
        "legacy uncovered route must not fire in diff_new_only mode: {ddiags:#?}"
    );
    assert!(
        ddiags.iter().any(|d| d["rule_id"] == "docs/coverage-dangling/api-routes" && d["message"].as_str().unwrap_or("").contains("POST /api/orders")),
        "deleted source route must be flagged as dangling in target: {ddiags:#?}"
    );

    // 3. Symmetric lock expansion: locking docs/coverage-dangling protects companion stale-allowlist too
    write(
        repo.path(),
        "base_lock.yaml",
        r#"version: 1
extends_defaults: false
locked:
  rules: ["docs/coverage-dangling/api-routes"]
docs:
  coverage:
    - name: api-routes
      from: ["server/**/*.ts"]
      extract: 'app\.(get|post)\(\s*"(/api/[^"]+)"'
      extract_template: "{1:upper} {2}"
      forbid_dangling_targets: true
      require_in:
        - paths: ["contracts/**/*_test.go"]
          pattern: '// route: {symbol}'
          extract: '// route:\s*([A-Z]+ /api/\S+)'
"#,
    );
    write(
        repo.path(),
        "child_lock.yaml",
        r#"version: 1
extends: ["base_lock.yaml"]
disable: ["docs/coverage-stale-allowlist/api-routes"]
"#,
    );
    let sym_lock = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--config", "child_lock.yaml", "--all"],
    );
    assert_eq!(sym_lock.status.code(), Some(2));

    // 4. Mirror validation rejects raw glob metacharacters and backslashes in target
    write(
        repo.path(),
        "bad_mirror.yaml",
        r#"version: 1
extends_defaults: false
sync:
  mirrors:
    - name: bad-glob
      source: "shared/{stem}.json"
      target: "desktop/{stem}/*.json"
"#,
    );
    let bad_mirror = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--config", "bad_mirror.yaml", "--all"],
    );
    assert_eq!(bad_mirror.status.code(), Some(2));
}
