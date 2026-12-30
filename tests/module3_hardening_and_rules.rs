mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn package_hardening_checks_pnpm_and_exotic_deps_and_locked_policy() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
structure:
  package_hardening:
    enabled: true
    pnpm_min_release_age_minutes: 10080
    allowlist: ["allowed-git", "stale-pkg"]
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 60\nblockExoticSubdeps: false\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"bad-url":"https://evil.example/pkg.tgz","allowed-git":"git+https://ok.example/repo.git","safe":"^2.0.0"}}"#,
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rules: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rules.contains(&"structure/pnpm-minimum-release-age"));
    assert!(rules.contains(&"structure/pnpm-exotic-subdeps"));
    assert!(rules.contains(&"structure/pnpm-trust-policy"));
    assert!(rules.contains(&"structure/exotic-dependency"));
    assert!(rules.contains(&"structure/package-hardening-stale-allowlist"));

    // Clean configuration passes
    fs::write(
        repo.path().join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 10080\nblockExoticSubdeps: true\ntrustPolicy: no-downgrade\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"allowed-git":"git+https://ok.example/repo.git","safe":"^2.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
structure:
  package_hardening:
    enabled: true
    allowlist: ["allowed-git"]
"#,
    )
    .unwrap();
    let ok = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));

    // Locked package_hardening prevents child weakening
    let lock_repo = TempDir::new().unwrap();
    fs::write(
        lock_repo.path().join("base.yaml"),
        r#"
version: 1
structure:
  package_hardening:
    enabled: true
    pnpm_min_release_age_minutes: 10080
locked:
  rules: ["structure"]
"#,
    )
    .unwrap();
    fs::write(
        lock_repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends: ["base.yaml"]
structure:
  package_hardening:
    pnpm_min_release_age_minutes: 10
"#,
    )
    .unwrap();
    let locked_err = common::run_cli(lock_repo.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(locked_err.status.code(), Some(2));
}

#[test]
fn rules_subcommand_lists_filters_and_explains_effective_and_locked_rules() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("base.yaml"),
        r#"
version: 1
size:
  max_file_lines: 400
locked:
  rules: ["size/file-lines"]
  forbid_inline_ignore: true
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends: ["base.yaml"]
disable: ["pattern/no-only-tests"]
clones:
  enabled: true
structure:
  package_hardening:
    enabled: true
"#,
    )
    .unwrap();

    // JSON listing
    let all = common::run_cli(repo.path(), cfg_dir.path(), &["rules", "--format", "json"]);
    assert_eq!(all.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&all.stderr));
    let json: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    let rules = json["rules"].as_array().unwrap();
    assert!(rules.iter().any(|r| r["rule_id"] == "size/file-lines" && r["locked"] == true && r["suppressible"] == false));
    assert!(rules.iter().any(|r| r["rule_id"] == "clones/duplicate-structure"));
    assert!(rules.iter().any(|r| r["rule_id"] == "structure/pnpm-trust-policy"));
    assert!(!rules.iter().any(|r| r["rule_id"] == "pattern/no-only-tests"));

    // --locked-only
    let locked_only = common::run_cli(repo.path(), cfg_dir.path(), &["rules", "--locked-only", "--format", "json"]);
    assert_eq!(locked_only.status.code(), Some(0));
    let ljson: serde_json::Value = serde_json::from_slice(&locked_only.stdout).unwrap();
    assert_eq!(ljson["total"].as_u64(), Some(1));

    // --explain exact match + agent format
    let explain = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["rules", "--explain", "size/file-lines", "--format", "agent"],
    );
    assert_eq!(explain.status.code(), Some(0));
    let exp_txt = String::from_utf8_lossy(&explain.stdout);
    assert!(exp_txt.contains("RULE size/file-lines"));
    assert!(exp_txt.contains("locked=true"));
    assert!(exp_txt.contains("max=400"));

    // Unknown --explain exits 2 with JSON error envelope
    let unknown = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["rules", "--explain", "nonexistent/rule", "--format", "json"],
    );
    assert_eq!(unknown.status.code(), Some(2));
    let ujson: serde_json::Value = serde_json::from_slice(&unknown.stdout).unwrap();
    assert_eq!(ujson["ok"].as_bool(), Some(false));
}

#[test]
fn hardening_cargo_targets_rev_sha_and_rules_exact_disable_and_concrete_contracts() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
disable: ["graph", "plugin/untrusted"]
graph:
  forbid_imports:
    - name: no-raw-db
      from: ["src/**"]
      to: ["db/**"]
structure:
  package_hardening:
    enabled: true
    pnpm_min_release_age_minutes: 10080
sql:
  dialect: postgresql
  preset: safe
  paths: ["migrations/*.sql"]
  forbid_destructive_ddl: true
openapi:
  paths: ["api/*.yaml"]
class:
  forbid_reflection: true
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\nminimumReleaseAge: 10_080\nblockExoticSubdeps: true\ntrustPolicy: no-downgrade\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"gl":"gitlab:org/repo","aliased":"npm:@scope/pkg@latest","ok-alias":"npm:@scope/pkg@^1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("Cargo.toml"),
        concat!(
            "[package]\nname = \"demo\"\n",
            "[dependencies]\n",
            "mutable = { git = \"https://example.com/a.git\", rev = \"main\" }\n",
            "pinned = { git = \"https://example.com/b.git\", rev = \"0123456789abcdef\" }\n",
            "[target.'cfg(unix)'.dependencies]\n",
            "unix_wild = \"*\"\n",
        ),
    )
    .unwrap();

    // 1. package_hardening handles 10_080, gitlab:, npm:*@latest, mutable rev="main", and target.*.dependencies
    let chk = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(chk.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&chk.stdout));
    let cjson: serde_json::Value = serde_json::from_slice(&chk.stdout).unwrap();
    let diags = cjson["diagnostics"].as_array().unwrap();
    assert!(!diags.iter().any(|d| d["rule_id"] == "structure/pnpm-minimum-release-age"));
    let exotic_msgs: Vec<&str> = diags
        .iter()
        .filter(|d| d["rule_id"] == "structure/exotic-dependency")
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(exotic_msgs.len(), 4, "expected 4 exotic deps: {exotic_msgs:?}");
    assert!(exotic_msgs.iter().any(|m| m.contains("gl")));
    assert!(exotic_msgs.iter().any(|m| m.contains("aliased")));
    assert!(exotic_msgs.iter().any(|m| m.contains("mutable")));
    assert!(exotic_msgs.iter().any(|m| m.contains("unix_wild")));

    // 2. tea-guard rules: disable: ["graph"] does NOT mark graph/forbid/no-raw-db disabled,
    // plugin/untrusted is never listed as disabled, and sql/openapi/class emit concrete rule IDs.
    let rules_out = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["rules", "--include-disabled", "--format", "json"],
    );
    assert_eq!(rules_out.status.code(), Some(0));
    let rjson: serde_json::Value = serde_json::from_slice(&rules_out.stdout).unwrap();
    let rules = rjson["rules"].as_array().unwrap();
    assert!(rules.iter().any(|r| r["rule_id"] == "graph/forbid/no-raw-db" && r["status"] == "active"));
    assert!(!rules.iter().any(|r| r["rule_id"] == "plugin/untrusted"));
    assert!(rules.iter().any(|r| r["rule_id"] == "sql/destructive-ddl" && r["status"] == "active"));
    assert!(rules.iter().any(|r| r["rule_id"] == "openapi/remote-ref" && r["status"] == "active"));
    assert!(rules.iter().any(|r| r["rule_id"] == "class/forbid-reflection" && r["status"] == "active"));

    // 3. Locking structure/exotic-dependency symmetrically locks stale-allowlist against disable
    let lock_repo = TempDir::new().unwrap();
    fs::write(
        lock_repo.path().join("tea-guard.yaml"),
        r#"
version: 1
structure:
  package_hardening:
    enabled: true
locked:
  rules: ["structure/exotic-dependency"]
disable: ["structure/package-hardening-stale-allowlist"]
"#,
    )
    .unwrap();
    let locked_disable = common::run_cli(lock_repo.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(locked_disable.status.code(), Some(2));
}
