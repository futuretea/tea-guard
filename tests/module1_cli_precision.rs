mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn stacked_ignores_and_near_miss_hints_and_audit_mode() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-foo
      paths: ["src/**"]
      regex: "\\bfoo\\("
      message: "No foo"
    - id: no-bar
      paths: ["src/**"]
      regex: "\\bbar\\("
      message: "No bar"
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    // Stacked header ignores above first code line + stacked mid-file ignores
    fs::write(
        repo.path().join("src/stacked.ts"),
        concat!(
            "// tea-guard:ignore pattern/no-foo -- header stack 1\n",
            "// tea-guard:ignore pattern/no-bar -- header stack 2\n",
            "const a = foo() + bar();\n",
            "const ok = 1;\n",
            "// tea-guard:ignore pattern/no-foo -- mid stack 1\n",
            "// tea-guard:ignore pattern/no-bar -- mid stack 2\n",
            "export const b = foo() + bar() + a + ok;\n",
        ),
    )
    .unwrap();

    let ok = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));
    let json: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(json["suppressed_count"].as_u64(), Some(4));
    assert_eq!(json["complete"].as_bool(), Some(true));

    // --no-inline-ignores surfaces all 4 findings in memory without modifying files
    let audit = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--no-inline-ignores", "--format", "json"],
    );
    assert_eq!(audit.status.code(), Some(1));
    let audit_json: serde_json::Value = serde_json::from_slice(&audit.stdout).unwrap();
    assert_eq!(audit_json["suppressed_count"].as_u64(), Some(0));
    assert_eq!(audit_json["diagnostics"].as_array().unwrap().len(), 4);

    // Near-miss hint: wrong rule on same line & off-by-one line gap
    fs::write(
        repo.path().join("src/nearmiss.ts"),
        concat!(
            "// tea-guard:ignore pattern/no-bar -- wrong rule id\n",
            "export const x = foo();\n",
            "// tea-guard:ignore pattern/no-foo -- separated by blank line\n",
            "\n",
            "export const y = foo();\n",
        ),
    )
    .unwrap();
    let nm = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(nm.status.code(), Some(1));
    let nm_json: serde_json::Value = serde_json::from_slice(&nm.stdout).unwrap();
    let diags = nm_json["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 2);
    assert!(diags[0]["hint"].as_str().unwrap().contains("targets 'pattern/no-bar'"));
    assert!(diags[1]["hint"].as_str().unwrap().contains("line(s) away"));
}

#[test]
fn staged_mode_checks_index_ignores_worktree_and_guards_config_drift() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-bad
      paths: ["src/**"]
      regex: "BAD_TOKEN"
      message: "No BAD_TOKEN"
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/app.ts"), "export const ok = 1;\n").unwrap();
    common::git_commit_all(repo.path(), "init");

    // Empty staged changes -> exit 0 cleanly
    let empty = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(empty.status.code(), Some(0));
    let empty_json: serde_json::Value = serde_json::from_slice(&empty.stdout).unwrap();
    assert_eq!(empty_json["mode"].as_str(), Some("staged"));
    assert_eq!(empty_json["scanned_files"].as_u64(), Some(0));

    // Stage clean change, then add BAD_TOKEN only in unstaged working tree -> --staged must PASS!
    fs::write(repo.path().join("src/app.ts"), "export const ok = 2;\n").unwrap();
    common::run_git(repo.path(), &["add", "src/app.ts"]);
    fs::write(repo.path().join("src/app.ts"), "export const ok = BAD_TOKEN;\n").unwrap();
    let clean_staged = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(clean_staged.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&clean_staged.stdout));

    // Stage BAD_TOKEN, then remove it in working tree -> --staged must FAIL on staged blob!
    common::run_git(repo.path(), &["add", "src/app.ts"]);
    fs::write(repo.path().join("src/app.ts"), "export const ok = 3;\n").unwrap();
    let dirty_staged = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(dirty_staged.status.code(), Some(1));
    let dirty_json: serde_json::Value = serde_json::from_slice(&dirty_staged.stdout).unwrap();
    assert_eq!(dirty_json["diagnostics"].as_array().unwrap().len(), 1);

    // Unstaged modification to tea-guard.yaml aborts --staged with exit 2 and JSON error envelope
    fs::write(repo.path().join("tea-guard.yaml"), "version: 1\nextends_defaults: false\n").unwrap();
    let drift = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(drift.status.code(), Some(2));
    let err_json: serde_json::Value = serde_json::from_slice(&drift.stdout).unwrap();
    assert_eq!(err_json["ok"].as_bool(), Some(false));
    assert_eq!(err_json["exit_code"].as_i64(), Some(2));
}

#[test]
fn fail_on_warning_exit_code_output_file_and_complete_flag() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
pattern:
  rules:
    - id: warn-console
      paths: ["src/**"]
      regex: "console\\.log"
      severity: warn
      message: "Avoid console.log"
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/a.ts"), "console.log('hi');\n").unwrap();

    // Default --fail-on error exits 0 on warn-only
    let r_err = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(r_err.status.code(), Some(0));

    // --fail-on warn exits 1
    let r_warn = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--fail-on", "warn"]);
    assert_eq!(r_warn.status.code(), Some(1));

    // --warning-exit-code 42 exits 42 on warn-only
    let r_code = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--warning-exit-code", "42"],
    );
    assert_eq!(r_code.status.code(), Some(42));

    // Invalid --warning-exit-code 2 exits 2
    let r_bad = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--warning-exit-code", "2"],
    );
    assert_eq!(r_bad.status.code(), Some(2));

    // -o writes JSON report to file and keeps stdout empty
    let out_file = repo.path().join("out/check.json");
    let r_out = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &[
            "check",
            "--all",
            "--format",
            "json",
            "-o",
            out_file.to_str().unwrap(),
        ],
    );
    assert_eq!(r_out.status.code(), Some(0));
    assert!(r_out.stdout.is_empty());
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&out_file).unwrap()).unwrap();
    assert_eq!(written["diagnostics"].as_array().unwrap().len(), 1);
    assert_eq!(written["complete"].as_bool(), Some(true));

    // --files reports complete=false and skipped_engines
    let r_files = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--files", "src/a.ts", "--format", "json"],
    );
    assert_eq!(r_files.status.code(), Some(0));
    let files_json: serde_json::Value = serde_json::from_slice(&r_files.stdout).unwrap();
    assert_eq!(files_json["complete"].as_bool(), Some(false));
    assert!(files_json["skipped_engines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str() == Some("graph")));
}

#[test]
fn ignore_type_only_cycles_gitattributes_and_web_route_test_guard() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join(".gitattributes"),
        "src/gen/** linguist-generated=true\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
size:
  enabled: true
  max_file_lines: 3
  exclude_tests: true
graph:
  no_cycles:
    - name: runtime-cycles
      paths: ["src/**"]
      ignore_type_only: true
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src/gen")).unwrap();
    fs::create_dir_all(repo.path().join("src/app/tests")).unwrap();
    // Type-only cycle: must pass with ignore_type_only: true
    fs::write(repo.path().join("src/a.ts"), "import type { B } from './b';\nexport type A = { b?: B };\n").unwrap();
    fs::write(repo.path().join("src/b.ts"), "import type { A } from './a';\nexport type B = { a?: A };\n").unwrap();
    // Oversized generated file excluded by .gitattributes
    fs::write(repo.path().join("src/gen/big.ts"), "export const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\n").unwrap();
    // Next.js route under app/tests/page.tsx is NOT a test file -> must trigger size/file-lines!
    fs::write(repo.path().join("src/app/tests/page.tsx"), "export const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\n").unwrap();
    // Fixture under tests/app/tests/page.tsx, __fixtures__, __mocks__, and *_tests.rs ARE test files
    fs::create_dir_all(repo.path().join("tests/app/tests")).unwrap();
    fs::write(repo.path().join("tests/app/tests/page.tsx"), "export const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\n").unwrap();
    fs::create_dir_all(repo.path().join("src/__fixtures__")).unwrap();
    fs::write(repo.path().join("src/__fixtures__/sample.ts"), "export const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\n").unwrap();
    fs::write(repo.path().join("src/stack_tests.rs"), "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n").unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "expected only app/tests/page.tsx size error: {diags:?}");
    assert_eq!(diags[0]["rule_id"].as_str(), Some("size/file-lines"));
    assert_eq!(diags[0]["file"].as_str(), Some("src/app/tests/page.tsx"));
}

#[test]
fn fail_on_none_enforces_unsuppressible_and_staged_unborn_head_checks_index_assets() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
size:
  enabled: true
  asset_budgets:
    - name: bundles
      paths: ["assets/*.bin"]
      max_bytes: 16
pattern:
  rules:
    - id: warn-note
      paths: ["src/**"]
      regex: "NOTE_WARN"
      severity: warn
      message: "Warn note"
    - id: err-bad
      paths: ["src/**"]
      regex: "ERR_BAD"
      message: "Err bad"
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::create_dir_all(repo.path().join("assets")).unwrap();
    // Unborn HEAD: stage config, clean src, and small 4-byte asset; write huge unstaged asset + untracked bad file
    fs::write(repo.path().join("src/a.ts"), "export const x = ERR_BAD;\n").unwrap();
    fs::write(repo.path().join("assets/bundle.bin"), "1234").unwrap();
    common::run_git(repo.path(), &["add", "tea-guard.yaml", "src/a.ts", "assets/bundle.bin"]);
    fs::write(repo.path().join("assets/bundle.bin"), "012345678901234567890123456789").unwrap();
    fs::write(repo.path().join("src/untracked.ts"), "export const u = ERR_BAD;\n").unwrap();

    // --staged on unborn HEAD: ignores oversized unstaged asset & untracked file; only sees staged src/a.ts
    let staged = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(staged.status.code(), Some(1));
    let sjson: serde_json::Value = serde_json::from_slice(&staged.stdout).unwrap();
    let sdiags = sjson["diagnostics"].as_array().unwrap();
    assert_eq!(sdiags.len(), 1, "expected only staged src/a.ts error: {sdiags:?}");
    assert_eq!(sdiags[0]["file"].as_str(), Some("src/a.ts"));

    // --fail-on none passes suppressible errors (exit 0)
    let none_ok = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--fail-on", "none"],
    );
    assert_eq!(none_ok.status.code(), Some(0));

    // --fail-on none + --warning-exit-code honors warning code on warnings
    fs::write(repo.path().join("src/a.ts"), "export const x = NOTE_WARN;\n").unwrap();
    fs::remove_file(repo.path().join("src/untracked.ts")).unwrap();
    fs::write(repo.path().join("assets/bundle.bin"), "1234").unwrap();
    let none_warn = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--fail-on", "none", "--warning-exit-code", "33"],
    );
    assert_eq!(none_warn.status.code(), Some(33));

    // --fail-on warn + --warning-exit-code conflicts (exit 2)
    let conflict = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--fail-on", "warn", "--warning-exit-code", "33"],
    );
    assert_eq!(conflict.status.code(), Some(2));

    // --fail-on none STILL exits 1 on unsuppressible meta/invalid-ignore
    fs::write(
        repo.path().join("src/a.ts"),
        "// tea-guard:ignore pattern/err-bad\nexport const x = 1;\n",
    )
    .unwrap();
    let unsupp = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--fail-on", "none", "--format", "json"],
    );
    assert_eq!(unsupp.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&unsupp.stdout));

    // Staged-only minified asset budget enforcement & unstaged config deletion drift guard
    fs::write(repo.path().join("src/a.ts"), "export const x = 1;\n").unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
size:
  enabled: true
  asset_budgets:
    - name: min-js
      paths: ["public/*.min.js"]
      max_bytes: 12
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("public")).unwrap();
    fs::write(repo.path().join("public/app.min.js"), "const a=1;").unwrap();
    common::git_commit_all(repo.path(), "commit baseline");

    // Stage ONLY an oversized minified JS asset (no regular source files staged) -> must FAIL with exit 1!
    fs::write(repo.path().join("public/app.min.js"), "const oversizedAssetPayload=1234567890;").unwrap();
    common::run_git(repo.path(), &["add", "public/app.min.js"]);
    let min_staged = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(min_staged.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&min_staged.stdout));
    let mjson: serde_json::Value = serde_json::from_slice(&min_staged.stdout).unwrap();
    assert_eq!(mjson["diagnostics"][0]["rule_id"].as_str(), Some("size/asset-budget/min-js"));

    // Unstaged deletion of tracked tea-guard.yaml must abort --staged with exit 2 (no silent fallback to defaults)
    fs::remove_file(repo.path().join("tea-guard.yaml")).unwrap();
    let del_cfg = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--staged", "--format", "json"]);
    assert_eq!(del_cfg.status.code(), Some(2), "stdout: {}", String::from_utf8_lossy(&del_cfg.stdout));
}
