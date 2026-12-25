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
fn scoped_pattern_rules_enforce_function_and_file_combinators_diff_locks_and_validation() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: btn-hover-guard
      paths: ["app/**/*.go"]
      within: function
      all_of:
        - '\bNewButton\('
        - 'SetBezelStyle\('
      unless_matching: 'SetShowsBorderOnlyWhileMouseInside\('
      mask_comments_and_strings: true
      message: "Bezelled buttons must enable hover border mode."
    - id: sidebar-radius
      paths: ["ui/**/*.css"]
      regex: '\.sidebar\b'
      all_of:
        - 'border-radius:'
      unless_matching: '--radius-concentric'
      message: "Sidebar must use concentric radius token."
"#,
    );
    write(
        repo.path(),
        "app/buttons.go",
        r#"package app

func goodBtn() {
	b := NewButton()
	b.SetBezelStyle(1)
	b.SetShowsBorderOnlyWhileMouseInside(true)
}

func legacyBadBtn() {
	b := NewButton()
	b.SetBezelStyle(1)
}
"#,
    );
    write(
        repo.path(),
        "ui/sidebar.css",
        ".sidebar {\n  border-radius: 12px;\n}\n/* --radius-concentric */\n",
    );
    common::git_commit_all(repo.path(), "init");

    // 1. Full scan catches legacyBadBtn (line 10) and skips goodBtn & compliant CSS.
    let all = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(all.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&all.stdout));
    let json: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "diags: {diags:?}");
    assert_eq!(diags[0]["rule_id"], "pattern/btn-hover-guard");
    assert_eq!(diags[0]["line"], 10);

    // 2. Diff mode: deleting unless_matching in goodBtn and on a separate line in sidebar.css triggers both rules.
    write(
        repo.path(),
        "app/buttons.go",
        r#"package app

func goodBtn() {
	b := NewButton()
	b.SetBezelStyle(1)
}

func legacyBadBtn() {
	b := NewButton()
	b.SetBezelStyle(1)
}
"#,
    );
    write(
        repo.path(),
        "ui/sidebar.css",
        ".sidebar {\n  border-radius: 12px;\n}\n",
    );
    let diff = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(diff.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&diff.stdout));
    let diff_json: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    let diff_diags = diff_json["diagnostics"].as_array().unwrap();
    assert_eq!(diff_diags.len(), 2, "diff_diags: {diff_diags:?}");
    assert!(diff_diags.iter().any(|d| d["rule_id"] == "pattern/btn-hover-guard" && d["line"] == 4));
    assert!(diff_diags.iter().any(|d| d["rule_id"] == "pattern/sidebar-radius" && d["file"] == "ui/sidebar.css"));

    // 3. Locking pattern/btn-hover-guard rejects modifying `within` or `unless_matching` in child config.
    write(
        repo.path(),
        "base.yaml",
        r#"version: 1
extends_defaults: false
locked: ["pattern/btn-hover-guard"]
pattern:
  rules:
    - id: btn-hover-guard
      paths: ["app/**/*.go"]
      within: function
      all_of: ['\bNewButton\(', 'SetBezelStyle\(']
      unless_matching: 'SetShowsBorderOnlyWhileMouseInside\('
      message: "Bezelled buttons must enable hover border mode."
"#,
    );
    write(
        repo.path(),
        "child-bad-lock.yaml",
        r#"version: 1
extends: ["base.yaml"]
pattern:
  rules:
    - id: btn-hover-guard
      paths: ["app/**/*.go"]
      within: file
      all_of: ['\bNewButton\(', 'SetBezelStyle\(']
      unless_matching: 'SetShowsBorderOnlyWhileMouseInside\('
      message: "Bezelled buttons must enable hover border mode."
"#,
    );
    let lock_res = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--config", "child-bad-lock.yaml"],
    );
    assert_eq!(lock_res.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&lock_res.stderr));

    // 4. Combining `query` with `within: function` / `all_of` / `unless_matching` is rejected (exit 2).
    write(
        repo.path(),
        "bad-query-mix.yaml",
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: bad-mix
      paths: ["app/**/*.go"]
      query: "(call_expression) @c"
      language: go
      within: function
      message: "bad"
"#,
    );
    let bad_mix = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--config", "bad-query-mix.yaml"],
    );
    assert_eq!(bad_mix.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&bad_mix.stderr));
}

#[test]
fn radar_reports_hidden_co_changes_revert_hotspots_and_honors_ignore_commit_patterns() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    write(
        repo.path(),
        "tea-guard.yaml",
        r#"version: 1
extends_defaults: false
co_change:
  - id: declared-pair
    when: ["src/declared_a.ts"]
    require: ["src/declared_b.ts"]
    message: "keep declared pair synced"
sync:
  key_parity:
    - name: i18n
      base: "locales/en.json"
      targets: ["locales/*.json"]
radar:
  max_commits: 10
  ignore_commit_patterns:
    - '^v?\d+\.\d+\.\d+$'
  co_change_min_commits: 3
  co_change_min_confidence_pct: 70
  top_hidden_co_changes: 5
"#,
    );
    write(repo.path(), "src/hidden_a.ts", "export const a = 1;\n");
    write(repo.path(), "src/hidden_b.ts", "export const b = 1;\n");
    write(repo.path(), "src/declared_a.ts", "export const da = 1;\n");
    write(repo.path(), "src/declared_b.ts", "export const db = 1;\n");
    write(repo.path(), "locales/en.json", "{\"ok\":\"OK\"}\n");
    write(repo.path(), "locales/zh.json", "{\"ok\":\"好\"}\n");
    common::git_commit_all(repo.path(), "feat: init");

    // Separate commits per pair so only genuinely coupled pairs share commits.
    for (idx, msg) in [
        (2, "feat: hidden pair 2"),
        (3, "Revert \"feat: broken change\""),
        (4, "revert(src): rollback change"),
    ] {
        write(repo.path(), "src/hidden_a.ts", &format!("export const a = {idx};\n"));
        write(repo.path(), "src/hidden_b.ts", &format!("export const b = {idx};\n"));
        common::git_commit_all(repo.path(), msg);
    }
    for idx in 2..=4 {
        write(repo.path(), "src/declared_a.ts", &format!("export const da = {idx};\n"));
        write(repo.path(), "src/declared_b.ts", &format!("export const db = {idx};\n"));
        common::git_commit_all(repo.path(), &format!("feat: declared {idx}"));
    }
    for idx in 2..=4 {
        write(repo.path(), "locales/en.json", &format!("{{\"ok\":\"OK {idx}\"}}\n"));
        write(repo.path(), "locales/zh.json", &format!("{{\"ok\":\"好 {idx}\"}}\n"));
        common::git_commit_all(repo.path(), &format!("i18n: locale {idx}"));
    }
    for ver in ["v1.0.1", "v1.0.2", "1.0.3"] {
        write(repo.path(), "VERSION", ver);
        common::git_commit_all(repo.path(), ver);
    }

    // JSON output
    let json_res = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(json_res.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&json_res.stderr));
    let rep: serde_json::Value = serde_json::from_slice(&json_res.stdout).unwrap();

    let hidden = rep["hidden_co_changes"].as_array().unwrap();
    assert!(
        hidden.iter().any(|h| {
            h["file_a"] == "src/hidden_a.ts"
                && h["file_b"] == "src/hidden_b.ts"
                && h["co_commits"].as_u64().unwrap() >= 3
        }),
        "hidden_co_changes: {hidden:?}"
    );
    assert!(
        !hidden.iter().any(|h| h["file_a"] == "src/declared_a.ts" && h["file_b"] == "src/declared_b.ts"),
        "declared co_change should be filtered out: {hidden:?}"
    );
    assert!(
        !hidden.iter().any(|h| h["file_a"] == "locales/en.json" && h["file_b"] == "locales/zh.json"),
        "sync.key_parity pair should be filtered out: {hidden:?}"
    );

    let reverts = rep["revert_hotspots"].as_array().unwrap();
    assert!(
        reverts.iter().any(|r| r["directory"] == "src" && r["revert_count"] == 2),
        "revert_hotspots: {reverts:?}"
    );

    // Agent & human formats include the new signals.
    let agent_res = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(agent_res.status.code(), Some(0));
    let agent_txt = String::from_utf8_lossy(&agent_res.stdout);
    assert!(agent_txt.contains("HIDDEN_CO_CHANGE src/hidden_a.ts <-> src/hidden_b.ts"), "{agent_txt}");
    assert!(agent_txt.contains("REVERT_HOTSPOT src"), "{agent_txt}");

    let human_res = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "human"]);
    assert_eq!(human_res.status.code(), Some(0));
    let human_txt = String::from_utf8_lossy(&human_res.stdout);
    assert!(human_txt.contains("Hidden co-change pairs"), "{human_txt}");
    assert!(human_txt.contains("Revert hotspots:"), "{human_txt}");

    // Invalid radar thresholds rejected (exit 2).
    write(
        repo.path(),
        "bad-radar.yaml",
        "version: 1\nradar:\n  co_change_min_commits: 1\n",
    );
    let bad = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["report", "--config", "bad-radar.yaml"],
    );
    assert_eq!(bad.status.code(), Some(2), "stderr: {}", String::from_utf8_lossy(&bad.stderr));
}
