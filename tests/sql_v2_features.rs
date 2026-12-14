mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn sql_v2_cli_diff_immutable_migrations_pg_online_ddl_and_snapshot_drift() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    fs::create_dir_all(repo.path().join("db/migrations")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "sql:\n",
            "  dialect: postgresql\n",
            "  paths: [\"db/**/*.sql\"]\n",
            "  check_foreign_key_integrity: true\n",
            "  require_foreign_key_index: true\n",
            "  forbid_redundant_indexes: true\n",
            "  forbid_modify_existing_migrations: true\n",
            "  forbid_duplicate_migration_versions: true\n",
            "  check_transaction_safety: true\n",
            "  require_concurrent_index: true\n",
            "  require_lock_timeout: true\n",
            "  require_not_valid_constraints: true\n",
            "  forbid_table_rewrite_ddl: true\n",
            "  forbid_float_types: true\n",
            "  require_timestamptz: true\n",
            "  schema_snapshot: \"db/schema.sql\"\n",
        ),
    )
    .unwrap();

    let v1 = concat!(
        "CREATE TABLE users (\n",
        "    id BIGINT PRIMARY KEY,\n",
        "    email TEXT NOT NULL,\n",
        "    created_at TIMESTAMPTZ NOT NULL\n",
        ");\n",
    );
    fs::write(repo.path().join("db/migrations/0001_init.sql"), v1).unwrap();
    fs::write(repo.path().join("db/schema.sql"), v1).unwrap();
    common::git_commit_all(repo.path(), "initial schema");

    // Baseline check --all must pass cleanly
    let ok_out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert!(
        ok_out.status.success(),
        "clean baseline failed: {}",
        String::from_utf8_lossy(&ok_out.stdout)
    );

    // Mutate committed migration + add new bad migration (missing lock_timeout, non-concurrent index, drifted snapshot)
    fs::write(
        repo.path().join("db/migrations/0001_init.sql"),
        format!("{v1}-- edited after commit\n"),
    )
    .unwrap();
    fs::write(
        repo.path().join("db/migrations/0002_add_orders.sql"),
        concat!(
            "ALTER TABLE users ADD COLUMN score DOUBLE PRECISION NOT NULL DEFAULT 0;\n",
            "CREATE INDEX idx_users_email ON users (email);\n",
        ),
    )
    .unwrap();

    let diff_out = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["check", "--diff", "HEAD", "--format", "json"],
    );
    assert_eq!(diff_out.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&diff_out.stdout).unwrap();
    let rule_ids: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["rule_id"].as_str())
        .collect();
    assert!(rule_ids.contains(&"sql/modified-migration"), "{rule_ids:?}");
    assert!(rule_ids.contains(&"sql/missing-lock-timeout"), "{rule_ids:?}");
    assert!(rule_ids.contains(&"sql/non-concurrent-index"), "{rule_ids:?}");
    assert!(rule_ids.contains(&"sql/float-type"), "{rule_ids:?}");
    assert!(rule_ids.contains(&"sql/schema-drift"), "{rule_ids:?}");
}

#[test]
fn sql_v2_cli_inline_ignore_suppresses_float_type_with_reason() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    fs::create_dir_all(repo.path().join("db")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "sql:\n",
            "  dialect: postgresql\n",
            "  paths: [\"db/*.sql\"]\n",
            "  forbid_float_types: true\n",
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("db/01_geo.sql"),
        concat!(
            "CREATE TABLE places (\n",
            "    id BIGINT PRIMARY KEY,\n",
            "    -- tea-guard:ignore sql/float-type -- WGS84 geographic coordinate\n",
            "    latitude DOUBLE PRECISION NOT NULL\n",
            ");\n",
        ),
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert!(
        out.status.success(),
        "expected inline SQL ignore to suppress float-type, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["suppressed_count"].as_u64(), Some(1));
}

#[test]
fn sql_preset_recommended_works_end_to_end_with_explicit_false_override() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("db")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "sql:\n",
            "  dialect: postgresql\n",
            "  paths: [\"db/*.sql\"]\n",
            "  preset: recommended\n",
            "  forbid_float_types: false\n",
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("db/01.sql"),
        concat!(
            "CREATE TABLE places (\n",
            "    id BIGINT PRIMARY KEY,\n",
            "    lat DOUBLE PRECISION NOT NULL,\n",
            "    created_at TIMESTAMP NOT NULL\n",
            ");\n",
        ),
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rule_ids: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["rule_id"].as_str())
        .collect();
    // `require_timestamptz` auto-enabled by PG recommended preset; `forbid_float_types` explicitly turned off
    assert!(rule_ids.contains(&"sql/timestamp-without-tz"), "{rule_ids:?}");
    assert!(!rule_ids.contains(&"sql/float-type"), "{rule_ids:?}");
}

#[test]
fn check_github_and_sarif_formats_render_spec_compliant_output() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("db")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "sql:\n",
            "  dialect: postgresql\n",
            "  paths: [\"db/*.sql\"]\n",
            "  preset: recommended\n",
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("db/01_init.sql"),
        "CREATE TABLE items (\n    id BIGINT PRIMARY KEY,\n    price DOUBLE PRECISION NOT NULL\n);\n",
    )
    .unwrap();

    // --format github
    let gh = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "github"]);
    assert_eq!(gh.status.code(), Some(1));
    let gh_stdout = String::from_utf8_lossy(&gh.stdout);
    assert!(
        gh_stdout.contains("::error file=db/01_init.sql,line=3,title=sql/float-type::"),
        "unexpected github output:\n{gh_stdout}"
    );
    assert!(gh_stdout.contains("%0Ahint: "), "expected escaped hint newline:\n{gh_stdout}");

    // --format sarif
    let sarif = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "sarif"]);
    assert_eq!(sarif.status.code(), Some(1));
    let doc: serde_json::Value = serde_json::from_slice(&sarif.stdout).unwrap();
    assert_eq!(doc["version"].as_str(), Some("2.1.0"));
    assert_eq!(doc["runs"][0]["tool"]["driver"]["name"].as_str(), Some("tea-guard"));
    let results = doc["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{doc:#}");
    assert_eq!(results[0]["ruleId"].as_str(), Some("sql/float-type"));
    assert_eq!(results[0]["level"].as_str(), Some("error"));
    assert_eq!(
        results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"].as_str(),
        Some("db/01_init.sql")
    );
    assert_eq!(
        results[0]["locations"][0]["physicalLocation"]["region"]["startLine"].as_u64(),
        Some(3)
    );
}

#[test]
fn smart_init_detects_sql_migrations_and_openapi_and_passes_check_out_of_the_box() {
    // 1. Clean PG migrations (.up.sql + .down.sql) + clean OpenAPI 3.1 spec -> active recommended + openapi
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("db/migrations")).unwrap();
    fs::create_dir_all(repo.path().join("api")).unwrap();
    fs::write(
        repo.path().join("db/migrations/0001_init.up.sql"),
        "CREATE TABLE users (\n    id BIGINT PRIMARY KEY,\n    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()\n);\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("db/migrations/0001_init.down.sql"),
        "DROP TABLE users;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("api/openapi.yaml"),
        "openapi: 3.1.0\ninfo:\n  title: Demo\n  version: 1.0.0\npaths:\n  /health:\n    get:\n      operationId: health\n      responses:\n        '200':\n          description: ok\n",
    )
    .unwrap();

    let init = common::run_cli(repo.path(), cfg_dir.path(), &["init"]);
    assert!(init.status.success(), "init failed: {}", String::from_utf8_lossy(&init.stderr));
    let generated = fs::read_to_string(repo.path().join("tea-guard.yaml")).unwrap();
    assert!(generated.contains("dialect: postgresql"), "{generated}");
    assert!(generated.contains("preset: recommended"), "{generated}");
    assert!(generated.contains("db/migrations/*.up.sql"), "{generated}");
    assert!(generated.contains("db/migrations/**"), "{generated}");
    assert!(generated.contains("api/openapi.yaml"), "{generated}");

    let check = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "human"]);
    assert!(
        check.status.success(),
        "check --all after smart init should pass cleanly:\n{}",
        String::from_utf8_lossy(&check.stdout)
    );

    // 2. Legacy PG migrations failing `recommended` (missing PK) but passing `safe` -> auto-selects `preset: safe`
    let legacy = TempDir::new().unwrap();
    fs::create_dir_all(legacy.path().join("drizzle")).unwrap();
    fs::write(
        legacy.path().join("drizzle/0000_init.sql"),
        "CREATE TABLE logs (msg TEXT NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW());\n",
    )
    .unwrap();
    let legacy_init = common::run_cli(legacy.path(), cfg_dir.path(), &["init"]);
    assert!(legacy_init.status.success());
    let legacy_yaml = fs::read_to_string(legacy.path().join("tea-guard.yaml")).unwrap();
    assert!(legacy_yaml.contains("dialect: postgresql"), "{legacy_yaml}");
    assert!(legacy_yaml.contains("preset: safe"), "{legacy_yaml}");
    let legacy_check =
        common::run_cli(legacy.path(), cfg_dir.path(), &["check", "--all", "--format", "human"]);
    assert!(
        legacy_check.status.success(),
        "check --all after legacy smart init should pass cleanly:\n{}",
        String::from_utf8_lossy(&legacy_check.stdout)
    );
}

#[test]
fn review_p1_sarif_uri_encoding_github_empty_file_and_init_edge_cases() {
    // P1-4 + P2-1 + P2-2: SARIF RFC 3986 URI encoding + ruleIndex, GitHub empty file omits line=
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/users/[id]")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "structure:\n",
            "  paths: [\"**\"]\n",
            "  max_files_per_dir: 1\n",
            "pattern:\n",
            "  rules:\n",
            "    - id: no-bad\n",
            "      paths: [\"src/**\"]\n",
            "      regex: \"BAD_TOKEN\"\n",
            "      message: \"bad, token: 100%\"\n",
        ),
    )
    .unwrap();
    fs::write(repo.path().join("a.txt"), "1\n").unwrap();
    fs::write(repo.path().join("b.txt"), "2\n").unwrap();
    fs::write(repo.path().join("src/users/[id]/page.ts"), "export const x = 'BAD_TOKEN';\n").unwrap();

    let gh = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "github"]);
    assert_eq!(gh.status.code(), Some(1));
    let gh_out = String::from_utf8_lossy(&gh.stdout);
    // Root-dir structure error has empty file -> must NOT emit `line=` without `file=`
    assert!(gh_out.contains("::error title=structure/max-files-per-dir::"), "{gh_out}");
    assert!(!gh_out.contains("::error line="), "{gh_out}");
    // Message escaping: `%` -> `%25`
    assert!(gh_out.contains("bad, token: 100%25"), "{gh_out}");

    let sarif = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "sarif"]);
    assert_eq!(sarif.status.code(), Some(1));
    let doc: serde_json::Value = serde_json::from_slice(&sarif.stdout).unwrap();
    let results = doc["runs"][0]["results"].as_array().unwrap();
    let pat_res = results
        .iter()
        .find(|r| r["ruleId"].as_str() == Some("pattern/no-bad"))
        .expect("pattern result must exist");
    assert!(pat_res["ruleIndex"].as_u64().is_some(), "{pat_res:#}");
    assert_eq!(
        pat_res["locations"][0]["physicalLocation"]["artifactLocation"]["uri"].as_str(),
        Some("src/users/%5Bid%5D/page.ts")
    );

    // P1-1 + P1-2 + P1-3: bracketed SQL root, Diesel up/down + _down.sql, unrelated JSON + valid spec/openapi.yaml
    let edge = TempDir::new().unwrap();
    fs::create_dir_all(edge.path().join("apps/[tenant]/migrations/2024_01_init")).unwrap();
    fs::create_dir_all(edge.path().join("db/migrations")).unwrap();
    fs::create_dir_all(edge.path().join("config")).unwrap();
    fs::create_dir_all(edge.path().join("spec")).unwrap();
    fs::write(
        edge.path().join("apps/[tenant]/migrations/2024_01_init/up.sql"),
        "CREATE TABLE tenants (id BIGINT PRIMARY KEY, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW());\n",
    )
    .unwrap();
    fs::write(
        edge.path().join("apps/[tenant]/migrations/2024_01_init/down.sql"),
        "DROP TABLE tenants;\n",
    )
    .unwrap();
    fs::write(
        edge.path().join("db/migrations/0001_orders.sql"),
        "CREATE TABLE orders (id BIGINT PRIMARY KEY, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW());\n",
    )
    .unwrap();
    fs::write(
        edge.path().join("db/migrations/0001_orders_down.sql"),
        "DROP TABLE orders;\n",
    )
    .unwrap();
    fs::write(
        edge.path().join("config/service.json"),
        "{\"name\": \"billing\", \"version\": \"3.1.0\", \"docs\": {\"openapi\": \"spec/openapi.yaml\"}}\n",
    )
    .unwrap();
    fs::write(
        edge.path().join("spec/openapi.yaml"),
        "openapi: 3.1.0\ninfo:\n  title: Billing\n  version: 1.0.0\npaths:\n  /ok:\n    get:\n      operationId: ok\n      responses:\n        '200':\n          description: ok\n",
    )
    .unwrap();

    let init = common::run_cli(edge.path(), cfg_dir.path(), &["init"]);
    assert!(init.status.success(), "init failed: {}", String::from_utf8_lossy(&init.stderr));
    let yaml = fs::read_to_string(edge.path().join("tea-guard.yaml")).unwrap();
    assert!(yaml.contains("apps/[[]tenant[]]/migrations/**/up.sql"), "{yaml}");
    assert!(yaml.contains("db/migrations/**/*_down.sql"), "{yaml}");
    assert!(yaml.contains("preset: recommended"), "{yaml}");
    assert!(yaml.contains("spec/openapi.yaml"), "{yaml}");
    assert!(!yaml.contains("config/service.json"), "{yaml}");

    let check = common::run_cli(edge.path(), cfg_dir.path(), &["check", "--all", "--format", "human"]);
    assert!(
        check.status.success(),
        "check --all after edge init should pass:\n{}",
        String::from_utf8_lossy(&check.stdout)
    );
}
