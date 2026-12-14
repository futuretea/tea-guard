mod common;

use common::run_cli;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use tempfile::TempDir;

fn sha256_of(s: &str) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(s.as_bytes()) {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[test]
fn extends_chain_verifies_sha256_computes_config_digest_and_rejects_cycles_and_escapes() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join(".tea-guard")).unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/ok.rs"), "pub fn ok() {}\n").unwrap();

    let base_yaml = r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-eval
      paths: ["src/**/*.rs"]
      regex: "EVIL_TOKEN"
      message: "No evil token"
"#;
    std::fs::write(dir.path().join(".tea-guard/base.yaml"), base_yaml).unwrap();
    let digest = sha256_of(base_yaml);

    // 1. Valid extends with matching sha256 -> exit 0 and JSON includes config_digest.
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        format!(
            r#"version: 1
extends:
  - path: .tea-guard/base.yaml
    sha256: "sha256:{digest}"
pattern:
  rules:
    - id: local-rule
      paths: ["src/**/*.rs"]
      regex: "LOCAL_FORBIDDEN"
      message: "Local rule"
"#
        ),
    )
    .unwrap();
    let out_ok = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(
        out_ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    let json: Value = serde_json::from_slice(&out_ok.stdout).unwrap();
    let cfg_digest = json["config_digest"].as_str().expect("config_digest must be present");
    assert!(cfg_digest.starts_with("sha256:"));
    assert_eq!(cfg_digest.len(), 7 + 64);

    // Confirm inherited parent rule actually fires.
    std::fs::write(dir.path().join("src/bad.rs"), "pub fn f() { let _ = EVIL_TOKEN; }\n").unwrap();
    let out_fire = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_fire.status.code(), Some(1));
    let fire_json: Value = serde_json::from_slice(&out_fire.stdout).unwrap();
    assert!(fire_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["rule_id"] == "pattern/no-eval"));

    // 2. Wrong sha256 digest fails closed (exit 2).
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        format!(
            "version: 1\nextends:\n  - path: .tea-guard/base.yaml\n    sha256: \"{}\"\n",
            "0".repeat(64)
        ),
    )
    .unwrap();
    let out_bad_sha = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out_bad_sha.status.code(), Some(2));

    // 3. Cycle A -> B -> A fails closed (exit 2).
    std::fs::write(
        dir.path().join(".tea-guard/a.yaml"),
        "version: 1\nextends: [.tea-guard/b.yaml]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".tea-guard/b.yaml"),
        "version: 1\nextends: [.tea-guard/a.yaml]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\nextends: [.tea-guard/a.yaml]\n",
    )
    .unwrap();
    let out_cycle = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out_cycle.status.code(), Some(2));

    // 4. Escaping path traversal fails closed (exit 2).
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\nextends: [../outside.yaml]\n",
    )
    .unwrap();
    let out_esc = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(out_esc.status.code(), Some(2));

    // 5. Unix symlink escaping repo root fails closed (exit 2).
    #[cfg(unix)]
    {
        let outside = TempDir::new().unwrap();
        let ext_cfg = outside.path().join("ext.yaml");
        std::fs::write(&ext_cfg, "version: 1\nextends_defaults: false\n").unwrap();
        std::os::unix::fs::symlink(&ext_cfg, dir.path().join(".tea-guard/link.yaml")).unwrap();
        std::fs::write(
            dir.path().join("tea-guard.yaml"),
            "version: 1\nextends: [.tea-guard/link.yaml]\n",
        )
        .unwrap();
        let out_sym = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
        assert_eq!(out_sym.status.code(), Some(2));
    }
}

#[test]
fn locked_rules_block_disable_override_relaxation_and_global_exclude_bypass() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join(".tea-guard")).unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::create_dir_all(dir.path().join("api")).unwrap();
    std::fs::write(dir.path().join("src/ok.rs"), "pub fn ok() {}\n").unwrap();
    std::fs::write(
        dir.path().join("api/v1.json"),
        r#"{"openapi":"3.0.3","info":{"title":"T","version":"1"},"paths":{"/a":{"get":{"operationId":"a","responses":{"200":{"description":"ok"}}}}}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".tea-guard/platform.yaml"),
        r#"version: 1
extends_defaults: false
size:
  enabled: true
  max_file_lines: 400
  max_func_lines: 60
pattern:
  rules:
    - id: no-shell
      paths: ["src/**/*.rs"]
      regex: "Command::new"
      message: "No shell"
sql:
  dialect: postgresql
  preset: recommended
  paths: ["migrations/**/*.sql"]
openapi:
  paths: ["api/v1.json"]
  require_operation_id: true
locked:
  rules:
    - pattern/no-shell
    - size/file-lines
    - sql/destructive-ddl
    - openapi/missing-operation-id
  forbid_global_exclude: true
"#,
    )
    .unwrap();

    // Valid tightening child: lowers max_file_lines to 300 and adds a local rule & second OpenAPI path -> PASS (exit 0).
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends: [.tea-guard/platform.yaml]
size:
  max_file_lines: 300
openapi:
  paths: ["api/v1.json"]
pattern:
  rules:
    - id: local-extra
      paths: ["src/**/*.rs"]
      regex: "LOCAL_ONLY"
      message: "Local"
"#,
    )
    .unwrap();
    let out_tight = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(
        out_tight.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_tight.stderr)
    );

    let forbidden_children = [
        // Attempt 1: disable locked rule
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndisable: [pattern/no-shell]\n",
        // Attempt 2: disable parent engine of locked rule
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndisable: [pattern]\n",
        // Attempt 3: override locked pattern rule ID
        "version: 1\nextends: [.tea-guard/platform.yaml]\npattern:\n  rules:\n    - id: no-shell\n      paths: [\"none/**\"]\n      regex: \"NEVER\"\n      message: \"bypass\"\n",
        // Attempt 4: relax locked size max_file_lines
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsize:\n  max_file_lines: 999\n",
        // Attempt 5: add size.exclude when size/file-lines is locked
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsize:\n  exclude: [\"src/**\"]\n",
        // Attempt 6: disable locked SQL rule inherited from preset: recommended
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  forbid_destructive_ddl: false\n",
        // Attempt 7: disable locked OpenAPI rule
        "version: 1\nextends: [.tea-guard/platform.yaml]\nopenapi:\n  require_operation_id: false\n",
        // Attempt 8: add top-level exclude when forbid_global_exclude is true
        "version: 1\nextends: [.tea-guard/platform.yaml]\nexclude: [\"src/**\"]\n",
    ];
    for (idx, child_yaml) in forbidden_children.iter().enumerate() {
        std::fs::write(dir.path().join("tea-guard.yaml"), child_yaml).unwrap();
        let out = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
        assert_eq!(
            out.status.code(),
            Some(2),
            "forbidden child #{idx} must fail with exit 2; stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn locked_forbid_inline_ignore_and_forbid_baseline_block_runtime_suppression() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/a.rs"),
        "// tea-guard:ignore pattern/no-shell -- trying to bypass\nfn f() { Command::new(\"sh\"); }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
pattern:
  rules:
    - id: no-shell
      paths: ["src/**/*.rs"]
      regex: "Command::new"
      message: "No shell"
baseline:
  path: tea-guard-baseline.yaml
  fail_on_stale: true
locked:
  rules:
    - pattern/no-shell
  forbid_inline_ignore: true
  forbid_baseline: true
"#,
    )
    .unwrap();

    // 1. --write-baseline must skip locked rules when forbid_baseline: true (0 entries written).
    let out_write = run_cli(dir.path(), cfg_dir.path(), &["check", "--write-baseline"]);
    assert_eq!(out_write.status.code(), Some(0));
    let written = std::fs::read_to_string(dir.path().join("tea-guard-baseline.yaml")).unwrap();
    assert!(written.contains("entries: []"));

    // 2. check --all must NOT suppress pattern/no-shell via inline ignore AND must emit meta/locked-ignore.
    let out_check = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_check.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&out_check.stdout).unwrap();
    let rule_ids: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rule_ids.contains(&"pattern/no-shell"));
    assert!(rule_ids.contains(&"meta/locked-ignore"));

    // 3. Manually putting the locked rule fingerprint into baseline emits meta/locked-baseline and still fails pattern/no-shell.
    let fp = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["rule_id"] == "pattern/no-shell")
        .unwrap()["fingerprint"]
        .as_str()
        .unwrap();
    std::fs::write(
        dir.path().join("tea-guard-baseline.yaml"),
        format!(
            "version: 1\nentries:\n  - rule_id: pattern/no-shell\n    file: src/a.rs\n    fingerprint: \"{fp}\"\n"
        ),
    )
    .unwrap();
    let out_bl = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out_bl.status.code(), Some(1));
    let bl_json: Value = serde_json::from_slice(&out_bl.stdout).unwrap();
    let bl_rules: Vec<&str> = bl_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(bl_rules.contains(&"pattern/no-shell"));
    assert!(bl_rules.contains(&"meta/locked-baseline"));
    assert!(
        !bl_rules.contains(&"meta/baseline-stale"),
        "blocked locked baseline entry must not also emit spurious stale diagnostic"
    );
}

#[test]
fn redteam_bypasses_blocked_multiparent_severity_aliases_plugins_primitives_and_diamond_works() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    std::fs::create_dir_all(dir.path().join(".tea-guard")).unwrap();
    std::fs::create_dir_all(dir.path().join("src/auth")).unwrap();
    std::fs::create_dir_all(dir.path().join("api")).unwrap();
    std::fs::write(dir.path().join("src/auth/mod.rs"), "pub fn auth() {}\n").unwrap();
    std::fs::write(
        dir.path().join("api/v1.json"),
        r#"{"openapi":"3.0.3","info":{"title":"T","version":"1"},"paths":{"/a":{"get":{"operationId":"a","tags":["core"],"responses":{"200":{"description":"ok"}}}}}}"#,
    )
    .unwrap();

    // Rich locked platform pack covering real SQL/OpenAPI/Graph/Plugin/Primitive/Structure/Docs/Meta IDs.
    std::fs::write(
        dir.path().join(".tea-guard/platform.yaml"),
        r#"version: 1
extends_defaults: true
size:
  enabled: true
  max_file_lines: 400
  exclude: ["generated/**"]
plugins:
  - id: sec-scan
    argv: ["echo", "ok"]
    protocol: exit-code
primitives:
  - name: auth-only
    entry: "src/auth/mod.rs"
    forbid_pattern: "RAW_SECRET"
structure:
  max_files_per_dir: 10
docs:
  paths: ["README.md"]
sql:
  dialect: postgresql
  preset: recommended
  paths: ["migrations/**/*.sql"]
  forbid_cascade_delete: true
  forbid_float_types: true
  multi_tenant:
    column: tenant_id
openapi:
  paths: ["api/v1.json"]
  require_operation_id: true
  require_explicit_response_fields: true
  allowed_tags: ["core"]
governance:
  on_empty_rule: warn
locked:
  rules:
    - size/file-lines
    - plugin/sec-scan
    - primitive/auth-only
    - graph/no-cycles
    - pattern/no-empty-catch
    - structure
    - docs
    - sql/cascade-delete
    - sql/float-type
    - sql/modified-migration
    - openapi/missing-operation-id
    - openapi/implicit-response-fields
    - meta/empty-rule-match
  forbid_global_exclude: true
"#,
    )
    .unwrap();

    // 1. P0-1: Multi-parent ordering bypass (`extends: [bypass, platform]`) MUST fail (exit 2).
    std::fs::write(
        dir.path().join(".tea-guard/bypass.yaml"),
        "version: 1\nextends_defaults: false\nexclude: [\"**\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\nextends:\n  - .tea-guard/bypass.yaml\n  - .tea-guard/platform.yaml\n",
    )
    .unwrap();
    assert_eq!(
        run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]).status.code(),
        Some(2),
        "multi-parent ordering bypass must fail closed"
    );

    // 2. Red-team bypass catalog (P0-2, P0-3, P0-4, P0-5, P0-6, P1-4).
    let attacks = [
        // P0-2: severity downgrade on locked SQL / OpenAPI
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  severity: warn\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nopenapi:\n  severity: info\n",
        // P0-3: real SQL & OpenAPI rule IDs + unprefixed disable aliases
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  forbid_cascade_delete: false\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  forbid_float_types: false\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  forbid_modify_existing_migrations: false\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nopenapi:\n  require_explicit_response_fields: false\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndisable: [no-cycles]\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndisable: [no-empty-catch]\n",
        // P0-4: unchecked auxiliary bypass fields
        "version: 1\nextends: [.tea-guard/platform.yaml]\nopenapi:\n  route_prefixes: [\"/none\"]\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nopenapi:\n  allowed_tags: [\"anything\"]\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  dialect: generic\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  multi_tenant:\n    column: id\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nstructure:\n  overrides:\n    - path: \"**\"\n      max_files: 99999\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\nstructure:\n  paths: [\"nonexistent/**\"]\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndocs:\n  ignore_patterns: [\"**\"]\n",
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndocs:\n  roots: [\"nonexistent\"]\n",
        // P0-5: locked plugin replacement
        "version: 1\nextends: [.tea-guard/platform.yaml]\nplugins:\n  - id: sec-scan\n    argv: [\"true\"]\n    protocol: exit-code\n",
        // P0-6: locked primitive disable via expanded rule ID
        "version: 1\nextends: [.tea-guard/platform.yaml]\ndisable: [pattern/auth-only]\n",
        // P1-4: weakening locked governance.on_empty_rule
        "version: 1\nextends: [.tea-guard/platform.yaml]\ngovernance:\n  on_empty_rule: off\n",
        // P1-3: duplicate extends entry
        "version: 1\nextends: [.tea-guard/platform.yaml, .tea-guard/platform.yaml]\n",
        // Round-2 P0-1: setting sql.schema_snapshot when parent left it None to exclude a migration
        "version: 1\nextends: [.tea-guard/platform.yaml]\nsql:\n  schema_snapshot: migrations/002_bad.sql\n",
    ];
    for (idx, yaml) in attacks.iter().enumerate() {
        std::fs::write(dir.path().join("tea-guard.yaml"), yaml).unwrap();
        let out = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
        assert_eq!(
            out.status.code(),
            Some(2),
            "attack #{idx} must fail with exit 2; stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Round-2 P1-1: multi-parent override shadowing stricter locked parent size/structure overrides -> exit 2.
    std::fs::write(
        dir.path().join(".tea-guard/strict-ov.yaml"),
        r#"version: 1
extends_defaults: false
size:
  enabled: true
  max_file_lines: 600
  overrides:
    - paths: ["src/auth/**"]
      max_file_lines: 200
locked:
  rules: [size/file-lines]
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".tea-guard/shadow-ov.yaml"),
        r#"version: 1
extends_defaults: false
size:
  overrides:
    - paths: ["src/auth/**"]
      max_file_lines: 500
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\nextends:\n  - .tea-guard/shadow-ov.yaml\n  - .tea-guard/strict-ov.yaml\n",
    )
    .unwrap();
    assert_eq!(
        run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]).status.code(),
        Some(2),
        "prepended multi-parent override shadowing stricter locked parent override must fail closed"
    );

    // 3. P1-2: Diamond inheritance (leaf -> [team-a, team-b] -> base) with locked rules succeeds cleanly!
    std::fs::write(
        dir.path().join(".tea-guard/base.yaml"),
        r#"version: 1
extends_defaults: false
size:
  enabled: true
  max_file_lines: 400
  exclude: ["generated/**"]
pattern:
  rules:
    - id: no-secret
      paths: ["src/**/*.rs"]
      regex: "HARDCODED_SECRET"
      message: "No secret"
locked:
  rules:
    - size/file-lines
    - pattern/no-secret
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".tea-guard/team-a.yaml"),
        "version: 1\nextends: [.tea-guard/base.yaml]\npattern:\n  rules:\n    - id: team-a-rule\n      paths: [\"src/**/*.rs\"]\n      regex: \"TEAM_A_BAD\"\n      message: \"Team A\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".tea-guard/team-b.yaml"),
        "version: 1\nextends: [.tea-guard/base.yaml]\ngovernance:\n  fixtures_dir: .tea-guard/tests\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\nextends:\n  - .tea-guard/team-a.yaml\n  - .tea-guard/team-b.yaml\n",
    )
    .unwrap();
    let out_diamond = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(
        out_diamond.status.code(),
        Some(0),
        "diamond inheritance must pass cleanly; stdout={} stderr={}",
        String::from_utf8_lossy(&out_diamond.stdout),
        String::from_utf8_lossy(&out_diamond.stderr)
    );
}
