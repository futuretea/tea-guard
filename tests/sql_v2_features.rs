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
