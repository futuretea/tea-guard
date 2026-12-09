mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn cjs_test_suffixes_excluded_by_size_and_report_exclude_tests() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    // Place .test.cjs / .spec.cjs outside any `tests/` directory so the suffix list itself is verified.
    fs::create_dir_all(repo.path().join("gui")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nsize:\n  exclude_tests: true\n  max_file_lines: 20\n",
    )
    .unwrap();
    let big_cjs: String = (0..40).map(|i| format!("const t{i} = {i};\n")).collect();
    fs::write(repo.path().join("gui/nav.test.cjs"), &big_cjs).unwrap();
    fs::write(repo.path().join("gui/keys.spec.cjs"), &big_cjs).unwrap();
    fs::write(repo.path().join("gui/app.js"), "const ok = 1;\n").unwrap();
    common::git_commit_all(repo.path(), "init");

    let check = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(check.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&check.stdout));

    let report = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["report", "--exclude-tests", "--format", "json"],
    );
    assert_eq!(report.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
    let hotspots = json["hotspots"].as_array().unwrap();
    assert!(!hotspots.iter().any(|h| h["file"].as_str().unwrap().ends_with(".cjs")));
}

#[test]
fn go_local_replace_clears_orphans_and_enforces_graph_boundaries() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("cmd/app")).unwrap();
    fs::create_dir_all(repo.path().join("internal/ui")).unwrap();
    fs::create_dir_all(repo.path().join("third_party/yaml.v3")).unwrap();
    fs::write(
        repo.path().join("go.mod"),
        "module example.com/demo\n\nreplace gopkg.in/yaml.v3 => ./third_party/yaml.v3\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("third_party/yaml.v3/yaml.go"),
        "package yaml\nfunc Parse() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("cmd/app/main.go"),
        "package main\nimport \"gopkg.in/yaml.v3\"\nfunc main() { yaml.Parse() }\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("internal/ui/view.go"),
        "package ui\nimport \"gopkg.in/yaml.v3\"\nfunc Render() { yaml.Parse() }\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
graph:
  forbid_imports:
    - name: ui-no-yaml
      from: ["internal/ui/**"]
      to: ["third_party/yaml.v3/**"]
"#,
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    // 1. Report must NOT flag third_party/yaml.v3/yaml.go as orphan
    let rep = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep.status.code(), Some(0));
    let rjson: serde_json::Value = serde_json::from_slice(&rep.stdout).unwrap();
    let orphans = rjson["orphan_files"].as_array().unwrap();
    assert!(
        !orphans.iter().any(|o| o["file"].as_str() == Some("third_party/yaml.v3/yaml.go")),
        "replaced Go module should be referenced, not orphan: {orphans:?}"
    );

    // 2. Graph forbid_imports catches internal/ui importing replaced gopkg.in/yaml.v3
    let chk = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(chk.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&chk.stdout));
    let cjson: serde_json::Value = serde_json::from_slice(&chk.stdout).unwrap();
    assert!(
        cjson["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("graph/forbid/ui-no-yaml")),
        "expected graph/forbid/ui-no-yaml diagnostic: {cjson}"
    );
}

#[test]
fn co_change_enforces_line_filtered_and_deletion_sync_in_diff_mode_only() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("docs")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
co_change:
  - id: version-sync
    when: ["Cargo.toml"]
    when_matching: '^version\s*='
    require: ["package.json"]
    message: "Sync version to package.json"
  - id: docs-sums
    when: ["docs/**/*.md"]
    require: ["docs-index.sums"]
    message: "Regenerate docs-index.sums"
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[dependencies]\nserde = \"1\"\n",
    )
    .unwrap();
    fs::write(repo.path().join("package.json"), "{\"version\":\"0.1.0\"}\n").unwrap();
    fs::write(repo.path().join("docs/guide.md"), "# Guide\n").unwrap();
    fs::write(repo.path().join("docs-index.sums"), "abc  docs/guide.md\n").unwrap();
    common::git_commit_all(repo.path(), "init");

    // 1. Editing non-version line in Cargo.toml passes
    fs::write(
        repo.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[dependencies]\nserde = \"1\"\nregex = \"1\"\n",
    )
    .unwrap();
    let dep_only = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "agent"]);
    assert_eq!(dep_only.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&dep_only.stdout));

    // 2. Editing version line AND deleting docs/guide.md without syncing fails in diff mode
    fs::write(
        repo.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.2.0\"\n[dependencies]\nserde = \"1\"\n",
    )
    .unwrap();
    fs::remove_file(repo.path().join("docs/guide.md")).unwrap();

    let fail = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(fail.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&fail.stdout));
    let fjson: serde_json::Value = serde_json::from_slice(&fail.stdout).unwrap();
    let rules: Vec<&str> = fjson["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rules.contains(&"co-change/version-sync"), "rules: {rules:?}");
    assert!(rules.contains(&"co-change/docs-sums"), "rules: {rules:?}");

    // 3. --all mode produces zero co-change diagnostics
    let all_mode = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(all_mode.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&all_mode.stdout));

    // 4. Updating both required targets clears diff check
    fs::write(repo.path().join("package.json"), "{\"version\":\"0.2.0\"}\n").unwrap();
    fs::write(repo.path().join("docs-index.sums"), "\n").unwrap();
    let pass = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "agent"]);
    assert_eq!(pass.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&pass.stdout));

    // 5. Pure deletion of a line matching `when_matching` also triggers co-change
    common::git_commit_all(repo.path(), "sync");
    fs::write(
        repo.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\n[dependencies]\nserde = \"1\"\n",
    )
    .unwrap();
    let del_line = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(del_line.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&del_line.stdout));
    let djson: serde_json::Value = serde_json::from_slice(&del_line.stdout).unwrap();
    let diag = &djson["diagnostics"].as_array().unwrap()[0];
    assert_eq!(diag["rule_id"].as_str(), Some("co-change/version-sync"));
    assert_eq!(diag["engine"].as_str(), Some("co-change"));
}
