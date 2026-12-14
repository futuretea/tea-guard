mod common;

use common::{git_commit_all, init_git_repo, run_cli};
use serde_json::Value;
use tempfile::TempDir;

#[test]
fn baseline_suppresses_openapi_json_preserves_metadata_and_catches_stale_and_duplicates() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("api")).unwrap();
    std::fs::write(
        dir.path().join("api/openapi.json"),
        r#"{
  "openapi": "3.0.3",
  "info": { "title": "Orders", "version": "1.0.0" },
  "paths": {
    "/orders": {
      "get": {
        "responses": { "200": { "description": "ok" } }
      }
    }
  }
}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
openapi:
  paths: ["api/openapi.json"]
  require_operation_id: true
baseline:
  path: .tea-guard/baseline.yaml
  fail_on_stale: true
  require_reason: false
  require_owner: false
"#,
    )
    .unwrap();

    // 1. Before writing baseline, missing configured baseline file fails with exit 2.
    let out_missing = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out_missing.status.code(), Some(2));

    // 2. Write baseline from full scan -> exit 0.
    let out_write = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(
        out_write.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_write.stderr)
    );
    let baseline_path = dir.path().join(".tea-guard/baseline.yaml");
    assert!(baseline_path.exists());

    // 3. Re-running check --all is now clean (suppressed by baseline).
    let out_clean = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
    );
    assert_eq!(out_clean.status.code(), Some(0));
    let json: Value = serde_json::from_slice(&out_clean.stdout).unwrap();
    assert_eq!(json["diagnostics"].as_array().unwrap().len(), 0);
    assert_eq!(json["baseline_suppressed_count"], 1);

    // 4. Shifting line numbers inside api/openapi.json preserves fingerprint stability.
    std::fs::write(
        dir.path().join("api/openapi.json"),
        r#"{


  "openapi": "3.0.3",
  "info": {
    "title": "Orders",
    "description": "Added extra lines above paths",
    "version": "1.0.0"
  },
  "paths": {
    "/orders": {
      "get": {
        "responses": { "200": { "description": "ok" } }
      }
    }
  }
}"#,
    )
    .unwrap();
    let out_shifted = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(
        out_shifted.status.code(),
        Some(0),
        "stdout: {}",
        String::from_utf8_lossy(&out_shifted.stdout)
    );

    // 5. Enabling require_reason + require_owner fails until metadata is populated.
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
openapi:
  paths: ["api/openapi.json"]
  require_operation_id: true
baseline:
  path: .tea-guard/baseline.yaml
  fail_on_stale: true
  require_reason: true
  require_owner: true
"#,
    )
    .unwrap();
    let out_meta = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
    );
    assert_eq!(out_meta.status.code(), Some(1));
    let meta_json: Value = serde_json::from_slice(&out_meta.stdout).unwrap();
    let rule_ids: Vec<&str> = meta_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rule_ids.contains(&"meta/baseline-metadata"));

    // 6. Add reason & owner, then refresh with --write-baseline -> annotations preserved.
    let raw_b = std::fs::read_to_string(&baseline_path).unwrap();
    std::fs::write(
        &baseline_path,
        format!("{raw_b}    reason: \"v1 freeze\"\n    owner: \"team-orders\"\n"),
    )
    .unwrap();
    let out_refresh = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(out_refresh.status.code(), Some(0));
    let out_meta_ok = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out_meta_ok.status.code(), Some(0));

    // 7. Duplicate entry fails with meta/baseline-duplicate and MUST NOT emit spurious meta/baseline-stale.
    let valid_b = std::fs::read_to_string(&baseline_path).unwrap();
    let entry_block = valid_b.split("entries:\n").nth(1).unwrap();
    std::fs::write(&baseline_path, format!("{valid_b}{entry_block}")).unwrap();
    let out_dup = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
    );
    assert_eq!(out_dup.status.code(), Some(1));
    let dup_json: Value = serde_json::from_slice(&out_dup.stdout).unwrap();
    let dup_rules: Vec<&str> = dup_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(dup_rules.contains(&"meta/baseline-duplicate"));
    assert!(
        !dup_rules.contains(&"meta/baseline-stale"),
        "active duplicated entry must not emit spurious stale error: {dup_rules:?}"
    );

    // Restore valid baseline, then fix the OpenAPI issue -> stale baseline error!
    std::fs::write(&baseline_path, valid_b).unwrap();
    std::fs::write(
        dir.path().join("api/openapi.json"),
        r#"{
  "openapi": "3.0.3",
  "info": { "title": "Orders", "version": "1.0.0" },
  "paths": {
    "/orders": {
      "get": {
        "operationId": "listOrders",
        "responses": { "200": { "description": "ok" } }
      }
    }
  }
}"#,
    )
    .unwrap();
    let out_stale = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
    );
    assert_eq!(out_stale.status.code(), Some(1));
    let stale_json: Value = serde_json::from_slice(&out_stale.stdout).unwrap();
    assert!(stale_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["rule_id"] == "meta/baseline-stale"));
}

#[test]
fn diff_mode_avoids_false_stale_on_unchanged_files_and_catches_deleted_files() {
    let dir = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/legacy.rs"), "fn a() { panic!(\"old\"); }\n").unwrap();
    std::fs::write(dir.path().join("src/other.rs"), "fn b() {}\n").unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-panic
      paths: ["src/**/*.rs"]
      regex: "panic!"
      message: "Avoid panic!"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: true
"#,
    )
    .unwrap();

    let out_write = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(out_write.status.code(), Some(0));
    git_commit_all(dir.path(), "initial commit with baseline");

    // Touch only src/other.rs: diff mode must NOT falsely report src/legacy.rs as stale.
    std::fs::write(dir.path().join("src/other.rs"), "fn b() { let _x = 1; }\n").unwrap();
    let out_diff = run_cli(dir.path(), cfg_dir.path(), &["check", "--diff", "HEAD"]);
    assert_eq!(
        out_diff.status.code(),
        Some(0),
        "stdout: {}",
        String::from_utf8_lossy(&out_diff.stdout)
    );

    // Deleting src/legacy.rs makes its baseline entry definitely stale even in diff mode.
    std::fs::remove_file(dir.path().join("src/legacy.rs")).unwrap();
    let out_del = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["check", "--diff", "HEAD", "--format", "json"],
    );
    assert_eq!(out_del.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&out_del.stdout).unwrap();
    assert!(json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["rule_id"] == "meta/baseline-stale"));
}

#[test]
fn sarif_emits_partial_fingerprints_and_baseline_rejects_escaping_paths() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "fn x() { panic!(\"boom\"); }\n").unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-panic
      paths: ["src/**/*.rs"]
      regex: "panic!"
      message: "Avoid panic!"
"#,
    )
    .unwrap();

    let out = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "sarif"],
    );
    assert_eq!(out.status.code(), Some(1));
    let sarif: Value = serde_json::from_slice(&out.stdout).unwrap();
    let fp = sarif["runs"][0]["results"][0]["partialFingerprints"]["teaGuard/v1"]
        .as_str()
        .expect("SARIF result must include partialFingerprints.teaGuard/v1");
    assert!(fp.starts_with("tg1:"));
    assert_eq!(fp.len(), 28);

    // Path traversal in baseline.path must fail with config error (exit 2).
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\nextends_defaults: false\nbaseline:\n  path: \"../escape.yaml\"\n",
    )
    .unwrap();
    let out_esc = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out_esc.status.code(), Some(2));
}

#[test]
fn diff_mode_blocks_new_identical_sibling_above_or_below_baselined_finding() {
    let dir = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/app.ts"),
        "export function legacy() {\n  try { work(); } catch (e) {}\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  presets: ["no-empty-catch"]
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: true
"#,
    )
    .unwrap();

    let out_write = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(out_write.status.code(), Some(0));
    git_commit_all(dir.path(), "baseline legacy empty catch");

    // Insert a brand-new identical empty catch BELOW the legacy one -> MUST fail diff check!
    std::fs::write(
        dir.path().join("src/app.ts"),
        "export function legacy() {\n  try { work(); } catch (e) {}\n}\nexport function addedBelow() {\n  try { work(); } catch (e) {}\n}\n",
    )
    .unwrap();
    let out_below = run_cli(dir.path(), cfg_dir.path(), &["check", "--diff", "HEAD"]);
    assert_eq!(
        out_below.status.code(),
        Some(1),
        "new identical finding below baselined line must not reuse occ=0 fingerprint"
    );

    // Insert a brand-new identical empty catch ABOVE the legacy one -> MUST also fail diff check!
    std::fs::write(
        dir.path().join("src/app.ts"),
        "export function addedAbove() {\n  try { work(); } catch (e) {}\n}\nexport function legacy() {\n  try { work(); } catch (e) {}\n}\n",
    )
    .unwrap();
    let out_above = run_cli(dir.path(), cfg_dir.path(), &["check", "--diff", "HEAD"]);
    assert_eq!(
        out_above.status.code(),
        Some(1),
        "new identical finding above baselined line must not reuse occ=0 fingerprint"
    );
}

#[test]
fn corrupt_and_malformed_baselines_fail_closed_and_unsuppressible_cannot_be_baselined() {
    let dir = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/a.rs"),
        "// tea-guard:ignore pattern/no-panic\nfn x() { panic!(\"boom\"); }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-panic
      paths: ["src/**/*.rs"]
      regex: "panic!"
      message: "Avoid panic!"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: false
"#,
    )
    .unwrap();

    // 1. --write-baseline excludes unsuppressible meta/invalid-ignore, so check --all still fails on it.
    let out_write = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(out_write.status.code(), Some(0));
    let written = std::fs::read_to_string(dir.path().join("tea-guard-baseline.yaml")).unwrap();
    assert!(!written.contains("meta/invalid-ignore"));
    let out_check = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_check.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&out_check.stdout).unwrap();
    assert!(json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["rule_id"] == "meta/invalid-ignore"));

    // 2. Corrupt existing baseline fails --write-baseline with exit 2 without clobbering.
    std::fs::write(dir.path().join("tea-guard-baseline.yaml"), "version: [broken").unwrap();
    let out_corrupt = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(out_corrupt.status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("tea-guard-baseline.yaml")).unwrap(),
        "version: [broken"
    );

    // 3. Malformed baseline entry (invalid fingerprint) fails closed with exit 2 even when fail_on_stale: false & diff mode.
    std::fs::write(
        dir.path().join("tea-guard-baseline.yaml"),
        "version: 1\nentries:\n  - rule_id: pattern/no-panic\n    file: src/a.rs\n    fingerprint: \"bogus\"\n",
    )
    .unwrap();
    git_commit_all(dir.path(), "commit malformed baseline");
    let out_malformed = run_cli(dir.path(), cfg_dir.path(), &["check", "--diff", "HEAD"]);
    assert_eq!(out_malformed.status.code(), Some(2));

    // 4. Unix symlink escape rejected on both read and --write-baseline.
    #[cfg(unix)]
    {
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("outside-baseline.yaml");
        std::fs::write(&outside_file, "version: 1\nentries: []\n").unwrap();
        let link_path = dir.path().join("tea-guard-baseline.yaml");
        std::fs::remove_file(&link_path).unwrap();
        std::os::unix::fs::symlink(&outside_file, &link_path).unwrap();

        let out_sym_read = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
        assert_eq!(out_sym_read.status.code(), Some(2));
        let out_sym_write = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
        assert_eq!(out_sym_write.status.code(), Some(2));
    }
}
