mod common;

use common::{git_commit_all, init_git_repo, run_cli, run_git};
use serde_json::Value;
use tempfile::TempDir;

#[test]
fn scope_check_keeps_cross_dir_cycles_preserves_unsuppressible_and_avoids_out_of_scope_stale() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
graph:
  no_cycles:
    - name: all-cycles
      paths: ["src/**"]
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: true
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src/a")).unwrap();
    std::fs::create_dir_all(repo.path().join("src/b")).unwrap();
    std::fs::create_dir_all(repo.path().join("src/c")).unwrap();
    // Cross-dir cycle src/a <-> src/b (valid resolved imports) + eval in src/a & src/c + unresolved in src/c
    std::fs::write(
        repo.path().join("src/a/one.ts"),
        "import { two } from '../b/two';\neval('a');\nexport const one = two;\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/b/two.ts"),
        "import { one } from '../a/one';\nexport const two = one;\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/c/bad.ts"),
        "import './missing_dynamic_target';\neval('c');\n",
    )
    .unwrap();

    // Write baseline for all current violations, then replace src/c/bad.ts's baselined eval('c')
    // with a different eval('c2') so src/c/bad.ts's baseline entry is genuinely stale AND has an active error
    let w = run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(w.status.code(), Some(0));
    std::fs::write(
        repo.path().join("src/c/bad.ts"),
        "import './missing_dynamic_target';\neval('c2');\n",
    )
    .unwrap();

    // Confirm full-repo scan DOES report src/c/bad.ts stale baseline entry (proving S2 isn't vacuous)
    let full_stale = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(full_stale.status.code(), Some(1));
    let j_full: Value = serde_json::from_slice(&full_stale.stdout).unwrap();
    assert!(
        j_full["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "meta/baseline-stale"
                && d["message"].as_str().unwrap_or("").contains("src/c/bad.ts"))
    );

    // S2: --scope src/a must not flag src/c baseline entries as stale, and S1: filters unresolved & src/c violations
    let scoped_clean = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--scope", "src/a/**", "--format", "json"],
    );
    assert_eq!(scoped_clean.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&scoped_clean.stdout));
    let j: Value = serde_json::from_slice(&scoped_clean.stdout).unwrap();
    assert_eq!(j["schema_version"], 1);
    assert_eq!(j["scope"][0], "src/a/**");
    assert_eq!(j["unresolved_import_count"], 0);
    assert!(j["diagnostics"].as_array().unwrap().is_empty());

    // Regression: when fail_on_stale: false, an IN-SCOPE stale baseline warning MUST be preserved under --scope
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
graph:
  no_cycles:
    - name: all-cycles
      paths: ["src/**"]
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: false
"#,
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/a/one.ts"),
        "import { two } from '../b/two';\nexport const one = two;\n",
    )
    .unwrap();
    let scoped_warn = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--scope", "src/a/**", "--format", "json"],
    );
    assert_eq!(scoped_warn.status.code(), Some(0));
    let j_warn: Value = serde_json::from_slice(&scoped_warn.stdout).unwrap();
    assert_eq!(j_warn["exit_code"], 0);
    let warn_diags = j_warn["diagnostics"].as_array().unwrap();
    assert_eq!(warn_diags.len(), 1);
    assert_eq!(warn_diags[0]["rule_id"], "meta/baseline-stale");
    assert_eq!(warn_diags[0]["severity"], "warn");
    assert!(warn_diags[0]["message"].as_str().unwrap_or("").contains("src/a/one.ts"));

    // Restore eval('a') in src/a/one.ts before continuing to S1/S3 verification
    std::fs::write(
        repo.path().join("src/a/one.ts"),
        "import { two } from '../b/two';\neval('a');\nexport const one = two;\n",
    )
    .unwrap();

    // Remove baseline to verify S1 cross-dir cycle & S3 untrusted plugin stay visible under --scope
    std::fs::remove_file(repo.path().join("tea-guard-baseline.yaml")).unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
graph:
  no_cycles:
    - name: all-cycles
      paths: ["src/**"]
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
plugins:
  - id: custom
    argv: ["echo", "ok"]
    protocol: exit-code
"#,
    )
    .unwrap();

    let out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--scope", "src/a/**", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(1));
    let j2: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = j2["diagnostics"].as_array().unwrap();
    assert!(diags.iter().any(|d| d["rule_id"] == "graph/no-cycles"), "cycle must be kept: {diags:?}");
    assert!(diags.iter().any(|d| d["rule_id"] == "plugin/untrusted"), "untrusted plugin must be kept: {diags:?}");
    assert!(!diags.iter().any(|d| d["file"] == "src/c/bad.ts"), "out-of-scope file must be filtered: {diags:?}");
    assert_eq!(j2["unresolved_import_count"], 0);
}

#[test]
fn branch_merge_base_diff_and_subdir_root_report_work_end_to_end() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    let web = repo.path().join("packages/web");
    let other = repo.path().join("packages/other");
    std::fs::create_dir_all(web.join("src")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nextends_defaults: false\nsize:\n  max_file_lines: 5\n  legacy_growth_limit: 2\n",
    )
    .unwrap();
    std::fs::write(web.join("src/a.ts"), "1\n2\n3\n").unwrap();
    git_commit_all(repo.path(), "feat: initial");
    let base_branch = String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .current_dir(repo.path())
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();

    // S4: Branch commits + unstaged edits compared against merge-base via `--diff <base>...`
    run_git(repo.path(), &["checkout", "-b", "feat/grow"]);
    std::fs::write(web.join("src/a.ts"), "1\n2\n3\n4\n5\n6\n").unwrap();
    git_commit_all(repo.path(), "feat: cross size limit");
    // Unrelated commits in packages/other
    for i in 0..3 {
        std::fs::write(other.join("n.ts"), format!("export const n = {i};\n")).unwrap();
        git_commit_all(repo.path(), &format!("chore: other {i}"));
    }

    let diff_spec = format!("{base_branch}...");
    let out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--diff", &diff_spec, "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    let j: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["rule_id"] == "size/file-lines" && d["file"] == "packages/web/src/a.ts"));

    // S5: `report --root packages/web` strips prefix and keeps commits with loc > 0
    let rep = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["report", "--root", web.to_str().unwrap(), "--format", "json"],
    );
    assert_eq!(rep.status.code(), Some(0));
    let rj: Value = serde_json::from_slice(&rep.stdout).unwrap();
    let hotspots = rj["hotspots"].as_array().unwrap();
    assert!(
        hotspots.iter().any(|h| h["file"] == "src/a.ts" && h["loc"].as_u64().unwrap() > 0),
        "expected src/a.ts with loc > 0 in hotspots: {hotspots:?}"
    );
}

#[test]
fn files_fast_mode_checks_untracked_and_all_without_false_baseline_stale() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: true
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/legacy.ts"), "eval('legacy');\n").unwrap();
    std::fs::write(repo.path().join("src/old.ts"), "eval('old');\n").unwrap();
    // Baseline only src/legacy.ts
    let w = run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(w.status.code(), Some(0));
    // Rewrite baseline to contain only src/legacy.ts (so src/old.ts is unbaselined committed violation)
    let bl_path = repo.path().join("tea-guard-baseline.yaml");
    let filtered_bl = std::fs::read_to_string(&bl_path)
        .unwrap()
        .split("  - rule_id:")
        .enumerate()
        .filter(|(i, chunk)| *i == 0 || chunk.contains("src/legacy.ts"))
        .map(|(i, chunk)| if i == 0 { chunk.to_string() } else { format!("  - rule_id:{chunk}") })
        .collect::<String>();
    std::fs::write(&bl_path, filtered_bl).unwrap();
    git_commit_all(repo.path(), "feat: init");

    // Untracked new file with violation (S6)
    std::fs::write(repo.path().join("src/new.ts"), "eval('new');\n").unwrap();

    let out_new = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--files", "src/new.ts", "--format", "json"],
    );
    assert_eq!(out_new.status.code(), Some(1));
    let j_new: Value = serde_json::from_slice(&out_new.stdout).unwrap();
    assert_eq!(j_new["mode"], "files");
    assert!(j_new["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("Fast --files mode")));
    let diags_new = j_new["diagnostics"].as_array().unwrap();
    assert_eq!(diags_new.len(), 1);
    assert_eq!(diags_new[0]["rule_id"], "pattern/no-eval");
    assert_eq!(diags_new[0]["file"], "src/new.ts");

    // Committed unchanged file checked via `--files src/old.ts --all`
    let out_old = run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--files", "src/old.ts", "--all", "--format", "json"],
    );
    assert_eq!(out_old.status.code(), Some(1));
    let j_old: Value = serde_json::from_slice(&out_old.stdout).unwrap();
    assert_eq!(j_old["diagnostics"][0]["file"], "src/old.ts");

    // Escaping path rejected with exit 2
    let bad = run_cli(repo.path(), cfg_dir.path(), &["check", "--files", "../outside.ts"]);
    assert_eq!(bad.status.code(), Some(2));

    // Symlink pointing outside repo root rejected with exit 2 (I2)
    #[cfg(unix)]
    {
        let outside_dir = TempDir::new().unwrap();
        let outside_file = outside_dir.path().join("secret.ts");
        std::fs::write(&outside_file, "eval('outside');\n").unwrap();
        let link_path = repo.path().join("src/escape_link.ts");
        std::os::unix::fs::symlink(&outside_file, &link_path).unwrap();
        let bad_sym = run_cli(repo.path(), cfg_dir.path(), &["check", "--files", "src/escape_link.ts"]);
        assert_eq!(bad_sym.status.code(), Some(2));
    }
}

#[test]
fn prune_baseline_in_git_repo_keeps_unmodified_entries_and_never_adds_new_violations() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: true
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/fixed.ts"), "eval('e1');\n").unwrap();
    std::fs::write(repo.path().join("src/kept.ts"), "eval('e2');\n").unwrap();
    assert_eq!(run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]).status.code(), Some(0));

    // Add reason/owner metadata to kept.ts entry
    let bl_path = repo.path().join("tea-guard-baseline.yaml");
    let raw = std::fs::read_to_string(&bl_path).unwrap();
    let updated = raw.replacen(
        "message: \"no eval\"\n",
        "message: \"no eval\"\n    reason: \"debt-2\"\n    owner: \"team-x\"\n",
        2,
    );
    std::fs::write(&bl_path, updated).unwrap();
    git_commit_all(repo.path(), "feat: baseline");

    // Fix e1, leave e2 untouched on disk, introduce brand-new e3
    std::fs::write(repo.path().join("src/fixed.ts"), "const ok = 1;\n").unwrap();
    std::fs::write(repo.path().join("src/new_bad.ts"), "eval('e3');\n").unwrap();

    // S7 / I1: Run --prune-baseline WITHOUT --all inside real Git repo
    let pruned = run_cli(repo.path(), cfg_dir.path(), &["check", "--prune-baseline"]);
    assert_eq!(pruned.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&pruned.stderr));
    let after = std::fs::read_to_string(&bl_path).unwrap();
    assert!(after.contains("src/kept.ts"), "unmodified legacy entry must survive: {after}");
    assert!(after.contains("reason: \"debt-2\""));
    assert!(after.contains("owner: \"team-x\""));
    assert!(!after.contains("src/fixed.ts"), "fixed entry must be pruned: {after}");
    assert!(!after.contains("src/new_bad.ts"), "new violation must NEVER be added: {after}");
}

#[test]
fn report_emits_topology_dependency_todo_baseline_summaries_and_scoped_orphans() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
baseline:
  path: tea-guard-baseline.yaml
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src/a")).unwrap();
    std::fs::create_dir_all(repo.path().join("src/b")).unwrap();
    std::fs::create_dir_all(repo.path().join("src/utils/d3/d4/d5")).unwrap();
    std::fs::write(
        repo.path().join("src/a/foo_bar.ts"),
        "import { b } from '../b/app';\n// TODO: bare\n// FIXME(#123): linked\neval('1');\nexport const a = b;\n",
    )
    .unwrap();
    std::fs::write(repo.path().join("src/a/baz-qux.ts"), "// HACK: bare2\nexport const q = 1;\n").unwrap();
    std::fs::write(
        repo.path().join("src/b/app.ts"),
        "import { a } from '../a/foo_bar';\nexport const b = a;\n",
    )
    .unwrap();
    std::fs::write(repo.path().join("src/utils/d3/d4/d5/leaf.ts"), "export const x = 1;\n").unwrap();
    assert_eq!(run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]).status.code(), Some(0));

    // S8: Full report includes structure, dependency, todo, and baseline summaries
    let rep = run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep.status.code(), Some(0));
    let j: Value = serde_json::from_slice(&rep.stdout).unwrap();
    assert_eq!(j["schema_version"], 1);
    assert_eq!(j["structure_summary"]["max_depth"], 5);
    assert!(j["structure_summary"]["suspect_bucket_dirs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "src/utils"));
    assert!(j["structure_summary"]["mixed_naming_dirs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["directory"] == "src/a"));
    assert_eq!(j["dependency_summary"]["dir_cycles"].as_array().unwrap().len(), 1);
    assert_eq!(j["todo_summary"]["total"], 3);
    assert_eq!(j["todo_summary"]["bare_count"], 2);
    assert_eq!(j["todo_summary"]["linked_count"], 1);
    assert_eq!(j["baseline_summary"]["total"], 1);

    // S9: Scoped report to src/a does NOT misreport src/a/foo_bar.ts as orphan (imported by src/b/app.ts)
    let scoped = run_cli(repo.path(), cfg_dir.path(), &["report", "--scope", "src/a", "--format", "json"]);
    assert_eq!(scoped.status.code(), Some(0));
    let sj: Value = serde_json::from_slice(&scoped.stdout).unwrap();
    let orphans = sj["orphan_files"].as_array().unwrap();
    assert!(!orphans.iter().any(|o| o["file"] == "src/a/foo_bar.ts"), "cross-scope imported file must not be orphan: {orphans:?}");
    assert!(orphans.iter().any(|o| o["file"] == "src/a/baz-qux.ts"));
}

#[test]
fn size_dual_thresholds_baselined_warn_never_masks_upgraded_error() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
size:
  enabled: true
  warn_file_lines: 10
  max_file_lines: 20
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: false
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("tea-guard-baseline.yaml"), "version: 1\nentries: []\n").unwrap();
    std::fs::write(repo.path().join("src/grow.ts"), "const x = 1;\n".repeat(15)).unwrap();

    // S11: 15 lines -> Warn (exit 0)
    let w_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(w_out.status.code(), Some(0));
    let wj: Value = serde_json::from_slice(&w_out.stdout).unwrap();
    assert_eq!(wj["diagnostics"].as_array().unwrap().len(), 1);
    assert_eq!(wj["diagnostics"][0]["severity"], "warn");

    // Baseline the Warn, then grow file to 25 lines -> Error MUST still fire (I4)
    assert_eq!(run_cli(repo.path(), cfg_dir.path(), &["check", "--write-baseline"]).status.code(), Some(0));
    std::fs::write(repo.path().join("src/grow.ts"), "const x = 1;\n".repeat(25)).unwrap();

    let e_out = run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(e_out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&e_out.stdout));
    let ej: Value = serde_json::from_slice(&e_out.stdout).unwrap();
    let err_diags: Vec<&Value> = ej["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["rule_id"] == "size/file-lines")
        .collect();
    assert_eq!(err_diags.len(), 1);
    assert_eq!(err_diags[0]["severity"], "error");
}

#[test]
fn test_rule_filter_and_scan_repo_excludes_fixtures_and_samples_violations() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-eval
      paths: ["src/**/*.ts"]
      regex: '\beval\('
      message: "Do not use eval()"
    - id: no-alert
      paths: ["src/**/*.ts"]
      regex: '\balert\('
      message: "Do not use alert()"
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/a.ts"), "eval('1');\n").unwrap();
    std::fs::write(repo.path().join("src/b.ts"), "eval('2');\n").unwrap();
    std::fs::write(repo.path().join("src/c.ts"), "eval('3');\n").unwrap();

    let r1 = repo.path().join(".tea-guard/tests/pattern/no-eval");
    std::fs::create_dir_all(r1.join("pass/src")).unwrap();
    std::fs::create_dir_all(r1.join("fail/src")).unwrap();
    std::fs::write(r1.join("pass/src/ok.ts"), "const x = 1;\n").unwrap();
    std::fs::write(r1.join("fail/src/bad.ts"), "eval('fixture');\n").unwrap();

    let r2 = repo.path().join(".tea-guard/tests/pattern/no-alert");
    std::fs::create_dir_all(r2.join("fail/src")).unwrap();
    std::fs::write(r2.join("fail/src/bad.ts"), "alert('x');\n").unwrap();

    // S10
    let out = run_cli(
        repo.path(),
        cfg_dir.path(),
        &[
            "test",
            "--rule",
            "pattern/no-eval",
            "--scan-repo",
            "--sample-limit",
            "2",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["total"], 1);
    assert_eq!(json["passed"], 1);
    assert_eq!(json["cases"][0]["rule"], "pattern/no-eval");
    assert_eq!(json["cases"][0]["repo_existing_count"], 3);
    assert_eq!(json["cases"][0]["repo_samples"].as_array().unwrap().len(), 2);

    let bad = run_cli(repo.path(), cfg_dir.path(), &["test", "--rule", "pattern/nonexistent"]);
    assert_eq!(bad.status.code(), Some(2));
}
