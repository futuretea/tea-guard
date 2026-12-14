mod common;

use common::run_cli;
use serde_json::Value;
use tempfile::TempDir;

#[test]
fn empty_rule_match_respects_off_warn_error_and_aggregates_multi_glob_rules() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/ok.rs"), "pub fn ok() {}\n").unwrap();

    let make_cfg = |action: &str| {
        format!(
            r#"version: 1
extends_defaults: false
governance:
  on_empty_rule: {action}
pattern:
  rules:
    - id: multi-glob-live
      paths: ["src/**/*.rs", "src/**/*.ts"]
      regex: "FORBIDDEN_LIVE"
      message: "Should not trigger empty-rule because .rs matched"
    - id: dead-glob-rule
      paths: ["nonexistent/**/*.rs"]
      regex: "FORBIDDEN_DEAD"
      message: "Dead rule matching 0 files"
"#
        )
    };

    // 1. off -> exit 0, no meta/empty-rule-match.
    std::fs::write(dir.path().join("tea-guard.yaml"), make_cfg("off")).unwrap();
    let out_off = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_off.status.code(), Some(0));
    let off_json: Value = serde_json::from_slice(&out_off.stdout).unwrap();
    assert_eq!(off_json["diagnostics"].as_array().unwrap().len(), 0);

    // 2. warn -> exit 0, emits warning ONLY for dead-glob-rule (not multi-glob-live).
    std::fs::write(dir.path().join("tea-guard.yaml"), make_cfg("warn")).unwrap();
    let out_warn = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_warn.status.code(), Some(0));
    let warn_json: Value = serde_json::from_slice(&out_warn.stdout).unwrap();
    let warn_diags = warn_json["diagnostics"].as_array().unwrap();
    assert_eq!(warn_diags.len(), 1);
    assert_eq!(warn_diags[0]["rule_id"], "meta/empty-rule-match");
    assert_eq!(warn_diags[0]["severity"], "warn");
    assert!(warn_diags[0]["message"]
        .as_str()
        .unwrap()
        .contains("pattern/dead-glob-rule"));

    // 3. error -> exit 1, unsuppressible error for dead-glob-rule.
    std::fs::write(dir.path().join("tea-guard.yaml"), make_cfg("error")).unwrap();
    let out_err = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_err.status.code(), Some(1));
    let err_json: Value = serde_json::from_slice(&out_err.stdout).unwrap();
    let err_diags = err_json["diagnostics"].as_array().unwrap();
    assert_eq!(err_diags.len(), 1);
    assert_eq!(err_diags[0]["rule_id"], "meta/empty-rule-match");
    assert_eq!(err_diags[0]["severity"], "error");
}

#[test]
fn tea_guard_test_verifies_pass_fail_exact_expectations_and_catches_dead_or_noisy_rules() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    // Include an untrusted plugin in config to prove `tea-guard test` stays pure-static and never executes plugins.
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
exclude:
  - ".tea-guard/tests/**"
plugins:
  - id: untrusted-probe
    argv: ["false"]
    protocol: exit-code
pattern:
  rules:
    - id: no-command
      paths: ["src/**/*.rs"]
      regex: "Command::new"
      mask_comments_and_strings: true
      message: "Do not spawn subprocesses in core."
    - id: dead-rule
      paths: ["never_matches/**/*.rs"]
      regex: "Command::new"
      message: "Dead rule"
"#,
    )
    .unwrap();

    // Case 1: valid passing fixture with inferred rule id + exact fail_expect.
    let c1 = dir.path().join(".tea-guard/tests/pattern/no-command");
    std::fs::create_dir_all(c1.join("pass/src")).unwrap();
    std::fs::create_dir_all(c1.join("fail/src")).unwrap();
    std::fs::write(
        c1.join("pass/src/clean.rs"),
        "// Command::new inside comment is masked\npub fn clean() {}\n",
    )
    .unwrap();
    std::fs::write(
        c1.join("fail/src/bad.rs"),
        "pub fn bad() {\n    let _ = Command::new(\"sh\");\n}\n",
    )
    .unwrap();
    std::fs::write(
        c1.join("case.yaml"),
        r#"fail_expect:
  - file: src/bad.rs
    line: 2
    severity: error
    message_contains: "subprocesses"
"#,
    )
    .unwrap();

    let out_pass = run_cli(dir.path(), cfg_dir.path(), &["test", "--format", "json"]);
    assert_eq!(
        out_pass.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_pass.stdout),
        String::from_utf8_lossy(&out_pass.stderr)
    );
    let pass_json: Value = serde_json::from_slice(&out_pass.stdout).unwrap();
    assert_eq!(pass_json["total"], 1);
    assert_eq!(pass_json["passed"], 1);
    assert_eq!(pass_json["failed"], 0);

    // Case 2: dead rule fails self-test because fail/ emits 0 matching diagnostics.
    let c2 = dir.path().join(".tea-guard/tests/pattern/dead-rule");
    std::fs::create_dir_all(c2.join("fail/src")).unwrap();
    std::fs::write(c2.join("fail/src/bad.rs"), "fn f() { Command::new(\"x\"); }\n").unwrap();

    // Case 3: noisy pass/ tree fails self-test because pass/ triggers the rule.
    let c3 = dir.path().join(".tea-guard/tests/noisy-case");
    std::fs::create_dir_all(c3.join("pass/src")).unwrap();
    std::fs::create_dir_all(c3.join("fail/src")).unwrap();
    std::fs::write(c3.join("case.yaml"), "rule: pattern/no-command\n").unwrap();
    std::fs::write(c3.join("pass/src/accidental.rs"), "fn f() { Command::new(\"x\"); }\n").unwrap();
    std::fs::write(c3.join("fail/src/bad.rs"), "fn f() { Command::new(\"x\"); }\n").unwrap();

    let out_fail = run_cli(dir.path(), cfg_dir.path(), &["test", "--format", "json"]);
    assert_eq!(out_fail.status.code(), Some(1));
    let fail_json: Value = serde_json::from_slice(&out_fail.stdout).unwrap();
    assert_eq!(fail_json["total"], 3);
    assert_eq!(fail_json["passed"], 1);
    assert_eq!(fail_json["failed"], 2);

    // Path traversal in --fixtures is rejected with exit 2.
    let out_esc = run_cli(dir.path(), cfg_dir.path(), &["test", "--fixtures", "../outside"]);
    assert_eq!(out_esc.status.code(), Some(2));
}

#[test]
fn tea_guard_test_verifies_baseline_stale_failure_mode() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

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

    let case = dir.path().join(".tea-guard/tests/meta/baseline-stale");
    std::fs::create_dir_all(case.join("fail/src")).unwrap();
    std::fs::write(case.join("fail/src/clean.rs"), "pub fn clean() {}\n").unwrap();
    std::fs::write(
        case.join("fail/tea-guard-baseline.yaml"),
        "version: 1\nentries:\n  - rule_id: pattern/no-panic\n    file: src/clean.rs\n    fingerprint: \"tg1:000000000000000000000000\"\n",
    )
    .unwrap();

    let out = run_cli(dir.path(), cfg_dir.path(), &["test"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn empty_rule_unsuppressible_layer_disable_and_fixture_security_hardening() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/ok.rs"), "pub fn ok() {}\n").unwrap();

    // 1. Disabled graph/layer/<stack>, non-rule size/exclude & structure/override, and default no-cycles
    //    must NOT emit empty-rule-match; meanwhile active dead rule cannot be disabled via `meta/empty-rule-match`.
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: true
disable:
  - meta/empty-rule-match
  - graph/layer/disabled-stack
governance:
  on_empty_rule: error
size:
  exclude: ["nonexistent_size/**"]
structure:
  paths: ["src/**"]
  overrides:
    - path: "nonexistent_dir"
      max_files: 5
graph:
  layer_stacks:
    - name: disabled-stack
      scope: "missing_scope/**"
      layers:
        - name: core
          paths: ["missing_scope/core/**"]
pattern:
  rules:
    - id: dead-rule
      paths: ["missing_pat/**/*.rs"]
      regex: "BOOM"
      message: "Dead"
"#,
    )
    .unwrap();
    let out_err = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_err.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&out_err.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "expected only pattern/dead-rule empty-rule error: {diags:?}");
    assert_eq!(diags[0]["rule_id"], "meta/empty-rule-match");
    assert!(diags[0]["message"].as_str().unwrap().contains("pattern/dead-rule"));

    // 2. --fixtures rejects backslash traversal and "." repo root (exit 2).
    let out_bs = run_cli(dir.path(), cfg_dir.path(), &["test", "--fixtures", r"..\outside"]);
    assert_eq!(out_bs.status.code(), Some(2));
    let out_dot = run_cli(dir.path(), cfg_dir.path(), &["test", "--fixtures", "."]);
    assert_eq!(out_dot.status.code(), Some(2));

    // 3. Empty fixtures directory fails closed (exit 2).
    std::fs::create_dir_all(dir.path().join(".tea-guard/empty-tests")).unwrap();
    let out_empty = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["test", "--fixtures", ".tea-guard/empty-tests"],
    );
    assert_eq!(out_empty.status.code(), Some(2));

    // 4. Case missing fail/ directory fails with exit 1.
    let no_fail = dir.path().join(".tea-guard/tests/pattern/no-fail-case");
    std::fs::create_dir_all(no_fail.join("pass/src")).unwrap();
    std::fs::write(no_fail.join("pass/src/ok.rs"), "pub fn ok() {}\n").unwrap();
    let out_no_fail = run_cli(dir.path(), cfg_dir.path(), &["test"]);
    assert_eq!(out_no_fail.status.code(), Some(1));

    // 5. case.yaml config escaping repo root fails closed (exit 2).
    std::fs::write(no_fail.join("case.yaml"), "config: ../outside.yaml\n").unwrap();
    let out_cfg_esc = run_cli(dir.path(), cfg_dir.path(), &["test"]);
    assert_eq!(out_cfg_esc.status.code(), Some(2));

    // 6. Symlink inside pass/ is rejected (exit 2) rather than silently skipped.
    #[cfg(unix)]
    {
        std::fs::remove_file(no_fail.join("case.yaml")).unwrap();
        std::fs::create_dir_all(no_fail.join("fail/src")).unwrap();
        std::fs::write(no_fail.join("fail/src/a.rs"), "pub fn a() {}\n").unwrap();
        let outside = TempDir::new().unwrap();
        let ext_file = outside.path().join("ext.rs");
        std::fs::write(&ext_file, "pub fn ext() {}\n").unwrap();
        std::os::unix::fs::symlink(&ext_file, no_fail.join("pass/src/link.rs")).unwrap();

        let out_sym = run_cli(dir.path(), cfg_dir.path(), &["test"]);
        assert_eq!(out_sym.status.code(), Some(2));
    }
}
