use super::*;
use crate::config::{parse_config_str, SqlDialectKind, SqlMultiTenantConfig, SqlRequiredIndex};

fn snap(rel_path: &str, content: &str) -> FileSnapshot {
    FileSnapshot {
        rel_path: rel_path.to_string(),
        line_count: content.lines().count(),
        content: content.to_string(),
    }
}

#[test]
fn fk_integrity_leading_index_and_cascade_rules() {
    let sql = r#"
CREATE TABLE users (
    id BIGINT PRIMARY KEY,
    email TEXT NOT NULL
);
CREATE TABLE orders (
    id BIGINT PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE SET NULL,
    owner_email TEXT NULL REFERENCES users(email) ON DELETE CASCADE,
    ext_id BIGINT NULL REFERENCES external_orgs(id)
);
CREATE INDEX idx_orders_ext ON orders (ext_id, id);
"#;
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        check_foreign_key_integrity: true,
        require_foreign_key_index: true,
        forbid_cascade_delete: true,
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &[snap("m/01.sql", sql)], None, "tea-guard.yaml").unwrap();
    assert!(diags.iter().any(|d| d.rule_id == "sql/invalid-fk-set-null" && d.message.contains("user_id")), "{diags:#?}");
    assert!(diags.iter().any(|d| d.rule_id == "sql/invalid-fk-target" && d.message.contains("email")), "{diags:#?}");
    assert!(!diags.iter().any(|d| d.rule_id == "sql/invalid-fk-target" && d.message.contains("external_orgs")), "{diags:#?}");
    assert!(diags.iter().any(|d| d.rule_id == "sql/cascade-delete" && d.message.contains("owner_email")), "{diags:#?}");
    // user_id & owner_email lack leading indexes; ext_id is covered by (ext_id, id)
    let fk_idx: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "sql/missing-fk-index")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(fk_idx.len(), 2, "{fk_idx:?}");
    assert!(!fk_idx.iter().any(|m| m.contains("ext_id")));
}

#[test]
fn redundant_indexes_partial_where_clause_and_multi_tenant_scoping() {
    let sql = r#"
CREATE TABLE users (
    id BIGINT PRIMARY KEY,
    tenant_id BIGINT NOT NULL,
    email TEXT NOT NULL,
    deleted_at TIMESTAMPTZ NULL
);
CREATE INDEX idx_tenant ON users (tenant_id);
CREATE INDEX idx_tenant_email ON users (tenant_id, email);
CREATE UNIQUE INDEX idx_email_only ON users (email);
CREATE UNIQUE INDEX idx_tenant_active_email ON users (tenant_id, email) WHERE deleted_at IS NULL;
CREATE TABLE countries (
    code TEXT PRIMARY KEY,
    iso_name TEXT NOT NULL UNIQUE
);
"#;
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        forbid_redundant_indexes: true,
        required_indexes: vec![SqlRequiredIndex {
            table: "users".into(),
            columns: vec!["tenant_id".into(), "email".into()],
            unique: true,
            leading_only: false,
            where_clause: Some("DELETED_AT is null".into()),
        }],
        multi_tenant: Some(SqlMultiTenantConfig {
            column: "tenant_id".into(),
            exclude_tables: vec![],
            require_on_all_tables: false,
        }),
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &[snap("m/01.sql", sql)], None, "tea-guard.yaml").unwrap();
    // idx_tenant is redundant prefix of idx_tenant_email; idx_email_only is unique so NOT redundant
    assert!(diags.iter().any(|d| d.rule_id == "sql/redundant-index" && d.message.contains("idx_tenant")), "{diags:#?}");
    assert!(!diags.iter().any(|d| d.rule_id == "sql/redundant-index" && d.message.contains("idx_email_only")), "{diags:#?}");
    // Partial index where_clause matched case-insensitively
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-index"), "{diags:#?}");
    // users.idx_email_only lacks tenant_id; countries has no tenant_id column so default mode does not flag it
    assert!(diags.iter().any(|d| d.rule_id == "sql/tenant-unscoped-unique" && d.message.contains("users")), "{diags:#?}");
    assert!(!diags.iter().any(|d| d.rule_id == "sql/tenant-unscoped-unique" && d.message.contains("countries")), "{diags:#?}");
}

#[test]
fn mysql_drop_inline_index_on_schema_qualified_table() {
    let v1 = "CREATE TABLE app.items (id BIGINT PRIMARY KEY, code VARCHAR(32) NOT NULL, INDEX idx_code (code));";
    let v2 = "DROP INDEX idx_code ON app.items;";
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Mysql,
        paths: vec!["m/*.sql".into()],
        required_indexes: vec![SqlRequiredIndex {
            table: "app.items".into(),
            columns: vec!["code".into()],
            unique: false,
            leading_only: false,
            where_clause: None,
        }],
        ..SqlConfig::default()
    };
    let diags = run_sql(
        &cfg,
        &[snap("m/01.sql", v1), snap("m/02.sql", v2)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-index" && d.message.contains("code")), "{diags:#?}");
}

#[test]
fn immutable_migrations_and_duplicate_version_checks() {
    let files = vec![
        snap("svc_a/0001_init.sql", "CREATE TABLE a (id INT PRIMARY KEY);"),
        snap("svc_a/V1__dup.sql", "CREATE TABLE a2 (id INT PRIMARY KEY);"),
        snap("svc_b/0001_init.sql", "CREATE TABLE b (id INT PRIMARY KEY);"),
        snap("svc_a/0002_new.sql", "CREATE TABLE a3 (id INT PRIMARY KEY);"),
    ];
    let mut baseline = DiffBaseline::default();
    baseline.changed_files.insert("svc_a/0001_init.sql".into());
    baseline.changed_files.insert("svc_a/0002_new.sql".into());
    baseline.added_files.insert("svc_a/0002_new.sql".into());
    baseline.deleted_files.insert("svc_a/0000_old.sql".into());

    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["**/*.sql".into()],
        forbid_modify_existing_migrations: true,
        forbid_duplicate_migration_versions: true,
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &files, Some(&baseline), "tea-guard.yaml").unwrap();
    // Modified existing + deleted existing flagged; newly added is allowed
    assert!(diags.iter().any(|d| d.rule_id == "sql/modified-migration" && d.file == "svc_a/0001_init.sql"));
    assert!(diags.iter().any(|d| d.rule_id == "sql/modified-migration" && d.file == "svc_a/0000_old.sql"));
    assert!(!diags.iter().any(|d| d.rule_id == "sql/modified-migration" && d.file == "svc_a/0002_new.sql"));
    // Duplicate version in svc_a flagged, svc_b/0001_init.sql in another dir is NOT flagged
    let dup: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "sql/duplicate-migration-version")
        .map(|d| d.file.as_str())
        .collect();
    assert_eq!(dup, vec!["svc_a/V1__dup.sql"]);
}

#[test]
fn postgres_online_ddl_transaction_safety_and_type_guards() {
    let v1_new_table = r#"
CREATE TABLE orders (
    id BIGINT PRIMARY KEY,
    created_at TIMESTAMP NOT NULL,
    amount DOUBLE PRECISION NOT NULL
);
CREATE INDEX idx_orders_new_tbl ON orders (created_at);
ALTER TABLE orders ADD COLUMN status TEXT NOT NULL;
"#;
    let v2_existing_bad = r#"
BEGIN;
CREATE INDEX CONCURRENTLY idx_orders_conc_tx ON orders (status);
COMMIT;
CREATE INDEX idx_orders_blocking ON orders (amount);
ALTER TABLE orders ADD COLUMN token TEXT NOT NULL DEFAULT gen_random_uuid();
ALTER TABLE orders ADD COLUMN bare_nn TEXT NOT NULL;
ALTER TABLE orders ADD CONSTRAINT chk_amt CHECK (amount >= 0);
"#;
    let v3_existing_good = r#"
SET lock_timeout = '5s';
ALTER TABLE orders ADD COLUMN ok_const TEXT NOT NULL DEFAULT 'pending';
ALTER TABLE orders ADD COLUMN ok_now TIMESTAMPTZ NOT NULL DEFAULT now();
ALTER TABLE orders ADD CONSTRAINT chk_ok CHECK (id > 0) NOT VALID;
CREATE INDEX CONCURRENTLY idx_orders_ok ON orders (ok_const);
"#;
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        check_transaction_safety: true,
        require_concurrent_index: true,
        require_lock_timeout: true,
        require_not_valid_constraints: true,
        forbid_table_rewrite_ddl: true,
        forbid_float_types: true,
        require_timestamptz: true,
        ..SqlConfig::default()
    };
    let files = vec![
        snap("m/01.sql", v1_new_table),
        snap("m/02.sql", v2_existing_bad),
        snap("m/03.sql", v3_existing_good),
    ];
    let diags = run_sql(&cfg, &files, None, "tea-guard.yaml").unwrap();
    // v1: newly created table exempt from online-DDL lock rules, but type rules fire
    assert!(diags.iter().any(|d| d.rule_id == "sql/timestamp-without-tz" && d.file == "m/01.sql"));
    assert!(diags.iter().any(|d| d.rule_id == "sql/float-type" && d.file == "m/01.sql"));
    assert!(!diags.iter().any(|d| d.rule_id == "sql/non-concurrent-index" && d.file == "m/01.sql"));
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-lock-timeout" && d.file == "m/01.sql"));
    // v2: all online-DDL violations fire
    assert!(diags.iter().any(|d| d.rule_id == "sql/concurrent-in-transaction" && d.file == "m/02.sql"));
    assert!(diags.iter().any(|d| d.rule_id == "sql/non-concurrent-index" && d.file == "m/02.sql"));
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-lock-timeout" && d.file == "m/02.sql"));
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-not-valid" && d.file == "m/02.sql"));
    assert_eq!(
        diags.iter().filter(|d| d.rule_id == "sql/table-rewrite-ddl" && d.file == "m/02.sql").count(),
        2
    );
    // v3: lock_timeout + constant/now() defaults + NOT VALID + CONCURRENTLY => 0 diagnostics
    assert!(!diags.iter().any(|d| d.file == "m/03.sql"), "{diags:#?}");
}

#[test]
fn mysql_charset_mixed_tx_and_sqlite_strict_guards() {
    let mysql_sql = r#"
CREATE TABLE legacy_t (
    id BIGINT PRIMARY KEY,
    name VARCHAR(64) CHARACTER SET utf8mb3
) DEFAULT CHARSET=utf8 COLLATE=utf8_general_ci;
BEGIN;
INSERT INTO legacy_t (id, name) VALUES (1, 'a');
ALTER TABLE legacy_t ADD COLUMN bio TEXT;
COMMIT;
CREATE TABLE modern_t (id BIGINT PRIMARY KEY) DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;
"#;
    let m_cfg = SqlConfig {
        dialect: SqlDialectKind::Mysql,
        paths: vec!["m/*.sql".into()],
        check_transaction_safety: true,
        require_utf8mb4: true,
        ..SqlConfig::default()
    };
    let m_diags = run_sql(&m_cfg, &[snap("m/01.sql", mysql_sql)], None, "tea-guard.yaml").unwrap();
    assert!(m_diags.iter().filter(|d| d.rule_id == "sql/legacy-utf8-charset").count() >= 3, "{m_diags:#?}");
    assert!(m_diags.iter().any(|d| d.rule_id == "sql/ddl-dml-mixed-transaction"), "{m_diags:#?}");

    let sqlite_sql = r#"
CREATE TABLE loose_t (id INTEGER PRIMARY KEY, price DECIMAL(10, 2));
CREATE TABLE good_t (id INTEGER PRIMARY KEY, price_cents INTEGER NOT NULL, note TEXT, raw BLOB, meta ANY) STRICT;
"#;
    let s_cfg = SqlConfig {
        dialect: SqlDialectKind::Sqlite,
        paths: vec!["s/*.sql".into()],
        require_strict_tables: true,
        ..SqlConfig::default()
    };
    let s_diags = run_sql(&s_cfg, &[snap("s/01.sql", sqlite_sql)], None, "tea-guard.yaml").unwrap();
    assert!(s_diags.iter().any(|d| d.rule_id == "sql/non-strict-table" && d.message.contains("loose_t")));
    assert!(s_diags.iter().any(|d| d.rule_id == "sql/invalid-strict-type" && d.message.contains("price")));
    assert!(!s_diags.iter().any(|d| d.message.contains("good_t")), "{s_diags:#?}");
}

#[test]
fn schema_snapshot_matches_equivalent_ddl_and_catches_drift() {
    let m1 = r#"
CREATE TABLE users (id BIGINT PRIMARY KEY, email VARCHAR(255) NOT NULL);
CREATE UNIQUE INDEX idx_users_email ON users (email);
"#;
    let m2 = "ALTER TABLE users ADD COLUMN active BOOLEAN NOT NULL DEFAULT true;";
    let snap_clean = r#"
-- Generated schema snapshot in different formatting/alias style
CREATE TABLE public.users (
    active BOOL NOT NULL,
    email CHARACTER VARYING(255) NOT NULL,
    id INT8 PRIMARY KEY
);
CREATE UNIQUE INDEX users_email_key ON public.users (email);
"#;
    let snap_drifted = r#"
CREATE TABLE users (
    id BIGINT PRIMARY KEY,
    email TEXT NULL
);
"#;
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["db/**/*.sql".into()],
        schema_snapshot: Some("db/schema.sql".into()),
        ..SqlConfig::default()
    };
    let clean_files = vec![
        snap("db/migrations/01.sql", m1),
        snap("db/migrations/02.sql", m2),
        snap("db/schema.sql", snap_clean),
    ];
    let clean = run_sql(&cfg, &clean_files, None, "tea-guard.yaml").unwrap();
    assert!(clean.is_empty(), "expected clean snapshot match, got {clean:#?}");

    let drift_files = vec![
        snap("db/migrations/01.sql", m1),
        snap("db/migrations/02.sql", m2),
        snap("db/schema.sql", snap_drifted),
    ];
    let drift = run_sql(&cfg, &drift_files, None, "tea-guard.yaml").unwrap();
    assert!(drift.iter().any(|d| d.rule_id == "sql/schema-drift" && d.message.contains("active")));
    assert!(drift.iter().any(|d| d.rule_id == "sql/schema-drift" && d.message.contains("type drift")));
    assert!(drift.iter().any(|d| d.rule_id == "sql/schema-drift" && d.message.contains("nullability drift")));
    assert!(drift.iter().any(|d| d.rule_id == "sql/schema-drift" && d.message.contains("UNIQUE INDEX (email)")));
}

#[test]
fn config_validation_rejects_dialect_mismatch_and_bad_options() {
    let bad_pg_on_sqlite = "version: 1\nsql:\n  dialect: sqlite\n  paths: [\"db/*.sql\"]\n  require_concurrent_index: true\n";
    assert!(parse_config_str(bad_pg_on_sqlite, None).is_err());

    let bad_mysql_on_pg = "version: 1\nsql:\n  dialect: postgresql\n  paths: [\"db/*.sql\"]\n  require_utf8mb4: true\n";
    assert!(parse_config_str(bad_mysql_on_pg, None).is_err());

    let bad_sqlite_on_mysql = "version: 1\nsql:\n  dialect: mysql\n  paths: [\"db/*.sql\"]\n  require_strict_tables: true\n";
    assert!(parse_config_str(bad_sqlite_on_mysql, None).is_err());

    let bad_where = "version: 1\nsql:\n  dialect: postgresql\n  paths: [\"db/*.sql\"]\n  required_indexes:\n    - table: users\n      columns: [email]\n      where_clause: \"SELECT * FROM bad\"\n";
    assert!(parse_config_str(bad_where, None).is_err());

    let bad_snap = "version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  schema_snapshot: \"../escape.sql\"\n";
    assert!(parse_config_str(bad_snap, None).is_err());
}

#[test]
fn review_p1_versions_lock_timeout_savepoint_and_pg_rewrites() {
    // P1-1: multi-segment date/semver prefixes must not collide; single-underscore v001_ must collide
    let ver_files = vec![
        snap("db/2024_01_15_000001_create_users.sql", "CREATE TABLE u1 (id INT PRIMARY KEY);"),
        snap("db/2024_01_16_000002_create_orders.sql", "CREATE TABLE u2 (id INT PRIMARY KEY);"),
        snap("db/1.0_init.sql", "CREATE TABLE u3 (id INT PRIMARY KEY);"),
        snap("db/1.1_alter.sql", "CREATE TABLE u4 (id INT PRIMARY KEY);"),
        snap("db/v001_init.sql", "CREATE TABLE u5 (id INT PRIMARY KEY);"),
        snap("db/v001_other.sql", "CREATE TABLE u6 (id INT PRIMARY KEY);"),
    ];
    let ver_cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["db/*.sql".into()],
        forbid_duplicate_migration_versions: true,
        ..SqlConfig::default()
    };
    let v_diags = run_sql(&ver_cfg, &ver_files, None, "tea-guard.yaml").unwrap();
    let dup_files: Vec<&str> = v_diags.iter().map(|d| d.file.as_str()).collect();
    assert_eq!(dup_files, vec!["db/v001_other.sql"], "{v_diags:#?}");

    // P1-2 + P1-3: SET LOCAL outside tx & after COMMIT, RESET lock_timeout, ROLLBACK TO SAVEPOINT,
    // nullable volatile default, BIGSERIAL, and GENERATED ... STORED
    let pg_v1 = "CREATE TABLE orders (id BIGINT PRIMARY KEY);";
    let pg_v2 = concat!(
        "SET LOCAL lock_timeout = '5s';\n",
        "ALTER TABLE orders ADD COLUMN a TEXT;\n",
        "BEGIN;\n",
        "SET LOCAL lock_timeout = '5s';\n",
        "SAVEPOINT sp1;\n",
        "ROLLBACK TO SAVEPOINT sp1;\n",
        "CREATE INDEX CONCURRENTLY idx_sp ON orders (a);\n",
        "COMMIT;\n",
        "ALTER TABLE orders ADD COLUMN b TEXT;\n",
        "SET lock_timeout = '5s';\n",
        "RESET lock_timeout;\n",
        "ALTER TABLE orders ADD COLUMN c TEXT;\n",
        "SET lock_timeout = '5s';\n",
        "ALTER TABLE orders ADD COLUMN tok UUID DEFAULT gen_random_uuid();\n",
        "ALTER TABLE orders ADD COLUMN seq BIGSERIAL;\n",
        "ALTER TABLE orders ADD COLUMN full_a TEXT GENERATED ALWAYS AS (a) STORED;\n",
    );
    let pg_cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        check_transaction_safety: true,
        require_lock_timeout: true,
        forbid_table_rewrite_ddl: true,
        ..SqlConfig::default()
    };
    let p_diags = run_sql(
        &pg_cfg,
        &[snap("m/01.sql", pg_v1), snap("m/02.sql", pg_v2)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    assert_eq!(
        p_diags.iter().filter(|d| d.rule_id == "sql/missing-lock-timeout").count(),
        3,
        "{p_diags:#?}"
    );
    assert!(p_diags.iter().any(|d| d.rule_id == "sql/concurrent-in-transaction"), "{p_diags:#?}");
    assert_eq!(
        p_diags.iter().filter(|d| d.rule_id == "sql/table-rewrite-ddl").count(),
        3,
        "{p_diags:#?}"
    );
}

#[test]
fn review_p1_mysql_drop_fk_and_snapshot_no_action_and_p2_fidelity() {
    // P1-4: MySQL ALTER TABLE DROP FOREIGN KEY removes FK from catalog
    let m1 = "CREATE TABLE users (id BIGINT PRIMARY KEY); CREATE TABLE orders (id BIGINT PRIMARY KEY, user_id BIGINT NOT NULL, CONSTRAINT fk_u FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE);";
    let m2 = "ALTER TABLE orders DROP FOREIGN KEY fk_u;";
    let m_cfg = SqlConfig {
        dialect: SqlDialectKind::Mysql,
        paths: vec!["m/*.sql".into()],
        forbid_cascade_delete: true,
        require_foreign_key_index: true,
        ..SqlConfig::default()
    };
    let m_diags = run_sql(&m_cfg, &[snap("m/01.sql", m1), snap("m/02.sql", m2)], None, "tea-guard.yaml").unwrap();
    assert!(m_diags.is_empty(), "dropped FK should not linger: {m_diags:#?}");

    // P1-5 + P2-8 + P2-9: omitted vs ON DELETE NO ACTION, USING INDEX PK, parent RENAME COLUMN, GIN & INCLUDE indexes
    let pg_m1 = concat!(
        "CREATE TABLE parents (id BIGINT CONSTRAINT pk_parents PRIMARY KEY);\n",
        "CREATE TABLE children (\n",
        "  id BIGINT NOT NULL,\n",
        "  parent_id BIGINT NOT NULL REFERENCES parents(id),\n",
        "  tags TEXT[] NOT NULL,\n",
        "  payload TEXT NOT NULL\n",
        ");\n",
        "CREATE UNIQUE INDEX idx_children_pk ON children (id);\n",
        "ALTER TABLE children ADD CONSTRAINT pk_children PRIMARY KEY USING INDEX idx_children_pk;\n",
        "CREATE INDEX idx_c_parent ON children (parent_id);\n",
        "CREATE INDEX idx_c_tags_gin ON children USING gin (tags);\n",
        "CREATE INDEX idx_c_tags_bt ON children (tags);\n",
        "CREATE INDEX idx_c_inc ON children (parent_id) INCLUDE (payload);\n",
        "CREATE INDEX idx_c_wide ON children (parent_id, id);\n",
        "ALTER TABLE parents RENAME COLUMN id TO pid;\n",
    );
    let pg_snap = concat!(
        "CREATE TABLE parents (pid BIGINT PRIMARY KEY);\n",
        "CREATE TABLE children (\n",
        "  id BIGINT PRIMARY KEY,\n",
        "  parent_id BIGINT NOT NULL REFERENCES parents(pid) ON DELETE NO ACTION,\n",
        "  tags TEXT[] NOT NULL,\n",
        "  payload TEXT NOT NULL\n",
        ");\n",
        "CREATE INDEX idx_c_parent ON children (parent_id);\n",
        "CREATE INDEX idx_c_tags_gin ON children USING gin (tags);\n",
        "CREATE INDEX idx_c_tags_bt ON children (tags);\n",
        "CREATE INDEX idx_c_inc ON children (parent_id) INCLUDE (payload);\n",
        "CREATE INDEX idx_c_wide ON children (parent_id, id);\n",
    );
    let pg_cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["db/*.sql".into()],
        require_primary_key: true,
        check_foreign_key_integrity: true,
        forbid_redundant_indexes: true,
        schema_snapshot: Some(" db/schema.sql ".into()),
        ..SqlConfig::default()
    };
    let diags = run_sql(
        &pg_cfg,
        &[snap("db/01.sql", pg_m1), snap("db/schema.sql", pg_snap)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    // Only idx_c_parent is redundant against idx_c_wide; GIN, INCLUDE, USING INDEX PK, parent rename, NO ACTION snapshot all pass!
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].rule_id, "sql/redundant-index");
    assert!(diags[0].message.contains("idx_c_parent"), "{diags:#?}");

    // P2-6, P2-7, P2-10: trailing LIMIT in where_clause, "." snapshot, SQLite TEMP table exempt
    assert!(parse_config_str("version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  required_indexes:\n    - table: t\n      columns: [a]\n      where_clause: \"a IS NULL LIMIT 1\"\n", None).is_err());
    assert!(parse_config_str("version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  schema_snapshot: \".\"\n", None).is_err());
    let s_cfg = SqlConfig {
        dialect: SqlDialectKind::Sqlite,
        paths: vec!["s/*.sql".into()],
        require_strict_tables: true,
        ..SqlConfig::default()
    };
    let s_diags = run_sql(&s_cfg, &[snap("s/01.sql", "CREATE TEMP TABLE scratch (price DECIMAL(10,2));")], None, "tea-guard.yaml").unwrap();
    assert!(s_diags.is_empty(), "{s_diags:#?}");
}

#[test]
fn pg_do_blocks_preserve_line_numbers_and_fail_closed_when_unclosed() {
    let pg_ok = concat!(
        "CREATE TABLE events (id BIGINT PRIMARY KEY, payload TEXT NOT NULL);\n",
        "DO $$\n",
        "BEGIN\n",
        "  EXECUTE 'CREATE TABLE events_p0 PARTITION OF events FOR VALUES WITH (MODULUS 2, REMAINDER 0)';\n",
        "END;\n",
        "$$;\n",
        "DO $body$ BEGIN PERFORM 1; END; $body$ LANGUAGE plpgsql;\n",
        "DO LANGUAGE plpgsql $$ BEGIN PERFORM 2; END; $$;\n",
        "DO 'BEGIN PERFORM 3; END;';\n",
        "INSERT INTO events (id, payload) VALUES (1, 'DO $$ literal $$;') ON CONFLICT (id) DO NOTHING;\n",
        "DELETE FROM events;\n", // line 11 — must preserve exact line number!
    );
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        forbid_unqualified_dml: true,
        require_primary_key: true,
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &[snap("m/01.sql", pg_ok)], None, "tea-guard.yaml").unwrap();
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].rule_id, "sql/unqualified-dml");
    assert_eq!(diags[0].line, 11, "line number after DO blocks drifted: {diags:#?}");

    // Unclosed DO block must still fail closed with sql/parse-error
    let unclosed = "CREATE TABLE ok (id INT PRIMARY KEY);\nDO $$ BEGIN PERFORM 1; END;\n";
    let err_diags = run_sql(&cfg, &[snap("m/02.sql", unclosed)], None, "tea-guard.yaml").unwrap();
    assert!(err_diags.iter().any(|d| d.rule_id == "sql/parse-error"), "{err_diags:#?}");
}

#[test]
fn composite_index_sort_direction_and_nulls_ordering() {
    let sql = concat!(
        "CREATE TABLE agent_versions (\n",
        "  id BIGINT PRIMARY KEY,\n",
        "  agent_id TEXT NOT NULL,\n",
        "  version INTEGER NOT NULL\n",
        ");\n",
        "CREATE INDEX idx_av_agent ON agent_versions (agent_id);\n",
        "CREATE UNIQUE INDEX idx_av_unique ON agent_versions (agent_id, version);\n",
        "CREATE INDEX idx_av_mixed_desc ON agent_versions (agent_id, version DESC);\n",
        "CREATE INDEX idx_av_mirror_desc ON agent_versions (agent_id DESC, version DESC);\n",
        "CREATE INDEX idx_av_nulls_first ON agent_versions (agent_id, version NULLS FIRST);\n",
    );
    let snap_sql = concat!(
        "CREATE TABLE agent_versions (id BIGINT PRIMARY KEY, agent_id TEXT NOT NULL, version INTEGER NOT NULL);\n",
        "CREATE INDEX idx_av_agent ON agent_versions (agent_id);\n",
        "CREATE UNIQUE INDEX idx_av_unique ON agent_versions (agent_id, version);\n",
        "CREATE INDEX idx_av_mixed_desc ON agent_versions (agent_id, version);\n",
        "CREATE INDEX idx_av_mirror_desc ON agent_versions (agent_id DESC, version DESC);\n",
        "CREATE INDEX idx_av_nulls_first ON agent_versions (agent_id, version NULLS FIRST);\n",
    );
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["db/*.sql".into()],
        forbid_redundant_indexes: true,
        schema_snapshot: Some("db/schema.sql".into()),
        ..SqlConfig::default()
    };
    let diags = run_sql(
        &cfg,
        &[snap("db/01.sql", sql), snap("db/schema.sql", snap_sql)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    let red: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "sql/redundant-index")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(red.len(), 2, "{red:#?}");
    assert!(red.iter().any(|m| m.contains("idx_av_agent")));
    assert!(red.iter().any(|m| m.contains("idx_av_mirror_desc")));
    // Mixed direction and NULLS FIRST must NOT be flagged as redundant
    assert!(!red.iter().any(|m| m.contains("idx_av_mixed_desc")));
    assert!(!red.iter().any(|m| m.contains("idx_av_nulls_first")));
    // Snapshot drift catches missing DESC on idx_av_mixed_desc
    assert!(
        diags
            .iter()
            .any(|d| d.rule_id == "sql/schema-drift" && d.message.contains("version DESC")),
        "{diags:#?}"
    );
}
