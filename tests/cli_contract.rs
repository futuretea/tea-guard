mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn cli_contract_covers_corrupt_config_init_overwrite_guard_and_invalid_diff() {
    let cfg_dir = TempDir::new().unwrap();

    // 1. Corrupt YAML returns exit code 2
    let bad_repo = TempDir::new().unwrap();
    fs::write(
        bad_repo.path().join("tea-guard.yaml"),
        "version: 1\nunknown_typo_field: true\n",
    )
    .unwrap();
    let bad = common::run_cli(bad_repo.path(), cfg_dir.path(), &["check"]);
    assert_eq!(bad.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(stderr.contains("unknown_typo_field"), "stderr: {stderr}");

    // 2. Invalid Tree-sitter query returns exit code 2
    let bad_q = TempDir::new().unwrap();
    fs::write(
        bad_q.path().join("tea-guard.yaml"),
        "version: 1\npattern:\n  rules:\n    - id: q\n      query: \"(bad_node_xyz\"\n      language: typescript\n      message: bad\n",
    )
    .unwrap();
    let q_out = common::run_cli(bad_q.path(), cfg_dir.path(), &["check"]);
    assert_eq!(q_out.status.code(), Some(2));

    // 3. tea-guard init creates passing config; second init without --force exits 2; --force exits 0
    let clean_repo = common::init_git_repo();
    fs::write(clean_repo.path().join("index.ts"), "export const ok = 1;\n").unwrap();
    common::git_commit_all(clean_repo.path(), "init");

    let init1 = common::run_cli(clean_repo.path(), cfg_dir.path(), &["init"]);
    assert_eq!(init1.status.code(), Some(0));
    assert!(clean_repo.path().join("tea-guard.yaml").exists());

    let check_after_init = common::run_cli(clean_repo.path(), cfg_dir.path(), &["check"]);
    assert_eq!(check_after_init.status.code(), Some(0));

    let init2 = common::run_cli(clean_repo.path(), cfg_dir.path(), &["init"]);
    assert_eq!(init2.status.code(), Some(2));

    let init_force = common::run_cli(clean_repo.path(), cfg_dir.path(), &["init", "--force"]);
    assert_eq!(init_force.status.code(), Some(0));

    // 4. Explicit unresolvable --diff ref exits 2
    let bad_diff = common::run_cli(
        clean_repo.path(),
        cfg_dir.path(),
        &["check", "--diff", "does-not-exist-ref"],
    );
    assert_eq!(bad_diff.status.code(), Some(2));
}

#[test]
fn cross_engine_ignore_suppresses_valid_directives_and_blocks_invalid_ignore() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nsize:\n  max_file_lines: 3\n",
    )
    .unwrap();
    // Header ignore suppresses size/file-lines on a 5-line file, and inline ignore suppresses toThrow()
    fs::write(
        repo.path().join("ok.test.ts"),
        "// tea-guard:ignore size/file-lines -- test fixture\nconst a = 1;\nconst b = 2;\nexpect(() => a + b).toThrow(); // tea-guard:ignore pattern/no-bare-to-throw -- intentional\nexport const c = 3;\n",
    )
    .unwrap();
    let ok = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));
    let json: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(json["suppressed_count"].as_u64(), Some(2));

    // Malformed ignore without reason triggers unsuppressible meta/invalid-ignore
    fs::write(
        repo.path().join("bad_ignore.ts"),
        "// tea-guard:ignore size/file-lines\nexport const x = 1;\n",
    )
    .unwrap();
    let bad = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(bad.status.code(), Some(1));
    let bad_json: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    let rules: Vec<&str> = bad_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rules.contains(&"meta/invalid-ignore"));
}

#[test]
fn top_of_file_standalone_ignore_suppresses_first_code_line_and_header_file_level() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
size:
  enabled: true
  max_file_lines: 3
  exclude: ["tea-guard.yaml"]
graph:
  layer_stacks:
    - name: app
      layers:
        - name: db
          paths: ["src/db/**"]
        - name: ui
          paths: ["src/ui/**"]
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src/db")).unwrap();
    fs::create_dir_all(repo.path().join("src/ui")).unwrap();
    fs::write(repo.path().join("src/ui/view.ts"), "export const v = 1;\n").unwrap();
    // Line 1 standalone ignore directly before first code line (line 2 import)
    fs::write(
        repo.path().join("src/db/bridge.ts"),
        "// tea-guard:ignore graph/layer/app -- intentional adapter bridge\nimport { v } from '../ui/view';\nexport const x = v;\n",
    )
    .unwrap();
    // File-header ignore on oversized 5-line file still suppresses size/file-lines
    fs::write(
        repo.path().join("src/ui/big.ts"),
        "// tea-guard:ignore size/file-lines -- generated\nexport const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\n",
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0), "stdout: {}\nstderr: {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["suppressed_count"].as_u64(), Some(2));
}

#[cfg(unix)]
#[test]
fn repo_confinement_blocks_outside_config_manifests_and_init_symlinks() {
    use std::os::unix::fs::symlink;

    let outside = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    let secret_file = outside.path().join("host_secret.yaml");
    fs::write(&secret_file, "TOP_SECRET_SENTINEL_VALUE: true\n").unwrap();

    // 1. Symlinked tea-guard.yaml pointing outside repo_root fails exit 2 without leaking content
    let r1 = TempDir::new().unwrap();
    symlink(&secret_file, r1.path().join("tea-guard.yaml")).unwrap();
    let out1 = common::run_cli(r1.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out1.status.code(), Some(2));
    let err1 = String::from_utf8_lossy(&out1.stderr);
    assert!(!err1.contains("TOP_SECRET_SENTINEL_VALUE"), "stderr leaked outside content: {err1}");

    // 2. languages.typescript.tsconfig with .. traversal or absolute path fails exit 2
    let r2 = TempDir::new().unwrap();
    fs::write(
        r2.path().join("tea-guard.yaml"),
        "version: 1\nlanguages:\n  typescript:\n    tsconfig: \"../outside.json\"\n",
    )
    .unwrap();
    assert_eq!(common::run_cli(r2.path(), cfg_dir.path(), &["check", "--all"]).status.code(), Some(2));

    let r2_abs = TempDir::new().unwrap();
    fs::write(
        r2_abs.path().join("tea-guard.yaml"),
        format!(
            "version: 1\nlanguages:\n  typescript:\n    tsconfig: \"{}\"\n",
            secret_file.display()
        ),
    )
    .unwrap();
    assert_eq!(common::run_cli(r2_abs.path(), cfg_dir.path(), &["check", "--all"]).status.code(), Some(2));

    // 3. tsconfig.json extends escaping repo_root fails exit 2
    let outside_ts = outside.path().join("outside_tsconfig.json");
    fs::write(&outside_ts, "{}").unwrap();
    let r3 = TempDir::new().unwrap();
    fs::create_dir_all(r3.path().join("sub")).unwrap();
    symlink(&outside_ts, r3.path().join("escape_ts.json")).unwrap();
    fs::write(
        r3.path().join("tsconfig.json"),
        "{\"extends\": \"./escape_ts.json\"}\n",
    )
    .unwrap();
    assert_eq!(common::run_cli(r3.path(), cfg_dir.path(), &["check", "--all"]).status.code(), Some(2));

    // 4. languages.go.go_mod traversal fails exit 2
    let r4 = TempDir::new().unwrap();
    fs::write(
        r4.path().join("tea-guard.yaml"),
        "version: 1\nlanguages:\n  go:\n    go_mod: \"../outside.mod\"\n",
    )
    .unwrap();
    assert_eq!(common::run_cli(r4.path(), cfg_dir.path(), &["check", "--all"]).status.code(), Some(2));

    // 5. tea-guard init refuses dangling symlink (no --force) and existing symlink (--force)
    let r5 = TempDir::new().unwrap();
    let dangling_target = outside.path().join("must_not_create.yaml");
    symlink(&dangling_target, r5.path().join("tea-guard.yaml")).unwrap();
    assert_eq!(common::run_cli(r5.path(), cfg_dir.path(), &["init"]).status.code(), Some(2));
    assert!(!dangling_target.exists(), "init must not create file through dangling symlink");

    let r6 = TempDir::new().unwrap();
    let victim = outside.path().join("victim.txt");
    fs::write(&victim, "ORIGINAL_CONTENT").unwrap();
    symlink(&victim, r6.path().join("tea-guard.yaml")).unwrap();
    assert_eq!(common::run_cli(r6.path(), cfg_dir.path(), &["init", "--force"]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(&victim).unwrap(), "ORIGINAL_CONTENT", "init --force must not clobber symlink target");
}
