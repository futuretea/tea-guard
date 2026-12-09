mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn pure_deletion_emptying_catch_block_fails_diff_check_without_regex_false_positive() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
pattern:
  rules:
    - id: no-fixme
      paths: ["src/**"]
      regex: "FIXME"
      message: "no FIXME"
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("src/svc.ts"),
        concat!(
            "// FIXME legacy comment\n",
            "const removedLine = 1;\n",
            "export function run() {\n",
            "  try {\n",
            "    return 1;\n",
            "  } catch (err) {\n",
            "    console.error(err);\n",
            "  }\n",
            "}\n",
        ),
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    // Purely delete line 2 (adjacent to legacy FIXME) and line 7 (making catch block empty)
    fs::write(
        repo.path().join("src/svc.ts"),
        concat!(
            "// FIXME legacy comment\n",
            "export function run() {\n",
            "  try {\n",
            "    return 1;\n",
            "  } catch (err) {\n",
            "  }\n",
            "}\n",
        ),
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rules: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rules.contains(&"pattern/no-empty-catch"), "rules: {rules:?}");
    assert!(!rules.contains(&"pattern/no-fixme"), "adjacent deletion must not trigger legacy regex: {rules:?}");
}

#[test]
fn docs_broken_path_catches_code_deletion_in_diff_mode_and_respects_excludes() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/core")).unwrap();
    fs::create_dir_all(repo.path().join("docs/archive")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
docs:
  paths: ["README.md", "docs/**/*.md"]
  exclude: ["docs/archive/**"]
  ignore_patterns: ["src/example/**"]
"#,
    )
    .unwrap();
    fs::write(repo.path().join("src/core/auth.ts"), "export const auth = 1;\n").unwrap();
    fs::write(
        repo.path().join("README.md"),
        "See `src/core/auth.ts:1` and `src/example/demo.ts` and `application/json`.\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("docs/archive/old.md"),
        "Legacy `src/core/never_existed.ts`.\n",
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    // Clean initially
    let ok = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "agent"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));

    // Delete code file WITHOUT editing README.md -> diff mode must still catch broken README ref
    fs::remove_file(repo.path().join("src/core/auth.ts")).unwrap();
    let broken = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(broken.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&broken.stdout));
    let json: serde_json::Value = serde_json::from_slice(&broken.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "diags: {diags:?}");
    assert_eq!(diags[0]["rule_id"].as_str(), Some("docs/broken-path"));
    assert_eq!(diags[0]["file"].as_str(), Some("README.md"));
}

#[test]
fn report_surfaces_orphans_stale_ignores_and_stale_overrides_without_running_plugins() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/shrunk")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
size:
  max_file_lines: 100
  overrides:
    - paths: ["src/shrunk/**"]
      max_file_lines: 300
structure:
  paths: ["src/**"]
  max_files_per_dir: 10
  overrides:
    - path: "src/shrunk"
      max_files: 20
plugins:
  - id: should-never-run
    argv: ["false"]
    protocol: exit-code
"#,
    )
    .unwrap();
    fs::write(repo.path().join("src/index.ts"), "import { live } from './live';\nexport const x = live;\n").unwrap();
    fs::write(
        repo.path().join("src/live.ts"),
        concat!(
            "// tea-guard:ignore size/file-lines -- no longer oversized\n",
            "// tea-guard:ignore plugin/should-never-run -- plugin ignore must not be flagged stale\n",
            "export const live = 1;\n",
        ),
    )
    .unwrap();
    fs::write(repo.path().join("src/shrunk/dead_helper.ts"), "export const dead = 42;\n").unwrap();
    common::git_commit_all(repo.path(), "init");

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();

    let orphans = json["orphan_files"].as_array().unwrap();
    assert_eq!(orphans.len(), 1, "orphans: {orphans:?}");
    assert_eq!(orphans[0]["file"].as_str(), Some("src/shrunk/dead_helper.ts"));

    let stale_ignores = json["stale_ignores"].as_array().unwrap();
    assert_eq!(stale_ignores.len(), 1, "stale_ignores: {stale_ignores:?}");
    assert_eq!(stale_ignores[0]["rule_id"].as_str(), Some("size/file-lines"));

    let stale_overrides = json["stale_overrides"].as_array().unwrap();
    assert_eq!(stale_overrides.len(), 2, "stale_overrides: {stale_overrides:?}");

    // Verify human and agent formats also succeed cleanly
    let agent = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(agent.status.code(), Some(0));
    let agent_txt = String::from_utf8_lossy(&agent.stdout);
    assert!(agent_txt.contains("ORPHAN src/shrunk/dead_helper.ts"), "{agent_txt}");
    assert!(agent_txt.contains("STALE_IGNORE src/live.ts:1"), "{agent_txt}");
    assert!(agent_txt.contains("STALE_OVERRIDE size/override[0]"), "{agent_txt}");
}

#[test]
fn size_exclude_tests_and_smart_init_work_out_of_the_box() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/core")).unwrap();
    fs::create_dir_all(repo.path().join("docs")).unwrap();
    fs::create_dir_all(repo.path().join("tests")).unwrap();

    fs::write(repo.path().join("src/core/app.ts"), "export const ok = 1;\n").unwrap();
    let big_test: String = (0..620).map(|i| format!("export const t{i} = {i};\n")).collect();
    fs::write(repo.path().join("tests/big.spec.ts"), big_test).unwrap();
    fs::write(repo.path().join("README.md"), "Valid `src/core/app.ts`.\n").unwrap();
    fs::write(repo.path().join("docs/legacy.md"), "Broken `src/core/gone.ts`.\n").unwrap();
    fs::create_dir_all(repo.path().join("docs/routes")).unwrap();
    fs::write(repo.path().join("docs/routes/[id].md"), "Broken `src/core/gone2.ts`.\n").unwrap();
    common::git_commit_all(repo.path(), "init");

    // Smart init generates config with exclude_tests: true and auto-excludes docs/legacy.md & docs/routes/[id].md
    let init = common::run_cli(repo.path(), cfg_dir.path(), &["init"]);
    assert_eq!(init.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&init.stderr));
    let yaml = fs::read_to_string(repo.path().join("tea-guard.yaml")).unwrap();
    assert!(yaml.contains("exclude_tests: true"), "yaml:\n{yaml}");
    assert!(yaml.contains("docs/legacy.md"), "yaml:\n{yaml}");
    assert!(yaml.contains("docs/routes/[[]id[]].md"), "glob metacharacters must be escaped:\n{yaml}");

    // Full check --all must pass immediately out of the box!
    let check_all = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(
        check_all.status.code(),
        Some(0),
        "smart init config should pass check --all immediately:\n{}\n{}",
        String::from_utf8_lossy(&check_all.stdout),
        String::from_utf8_lossy(&check_all.stderr)
    );

    // --minimal writes static template when --force is passed
    let init_min = common::run_cli(repo.path(), cfg_dir.path(), &["init", "--force", "--minimal"]);
    assert_eq!(init_min.status.code(), Some(0));
    let min_yaml = fs::read_to_string(repo.path().join("tea-guard.yaml")).unwrap();
    assert!(min_yaml.contains("# Incremental size ratchet thresholds:"), "min_yaml:\n{min_yaml}");
}
