use super::*;
use crate::config::{SqlDialectKind, SqlRequiredIndex};

fn snap(rel_path: &str, content: &str) -> FileSnapshot {
    FileSnapshot {
        rel_path: rel_path.to_string(),
        line_count: content.lines().count(),
        content: content.to_string(),
    }
}

const PG_V1: &str = r#"
CREATE TABLE public.orders (
    id BIGINT PRIMARY KEY,
    tenant_id BIGINT NOT NULL,
    code VARCHAR(64) NOT NULL,
    memo TEXT
);
CREATE UNIQUE INDEX idx_orders_tenant_code ON public.orders (tenant_id, code);
CREATE INDEX idx_orders_tenant_created ON public.orders (tenant_id, id, code);
COMMENT ON TABLE public.orders IS 'Customer orders';
COMMENT ON COLUMN public.orders.id IS 'Primary key';
COMMENT ON COLUMN public.orders.tenant_id IS 'Tenant owner';
COMMENT ON COLUMN public.orders.code IS 'Business code';
"#;

const PG_V2: &str = r#"
ALTER TABLE orders ADD COLUMN status VARCHAR(32) NOT NULL;
COMMENT ON COLUMN orders.status IS 'Order status';
DELETE FROM orders;
DROP TABLE legacy_tmp;
"#;

#[test]
fn postgres_replay_enforces_statement_rules_schema_invariants_and_index_contracts() {
    let files = vec![
        snap("migrations/V001__init.sql", PG_V1),
        snap("migrations/V002__alter.sql", PG_V2),
    ];
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["migrations/**/*.sql".into()],
        forbid_destructive_ddl: true,
        forbid_unqualified_dml: true,
        require_if_not_exists: true,
        require_primary_key: true,
        require_explicit_nullability: true,
        require_table_comment: true,
        require_column_comment: true,
        required_indexes: vec![
            SqlRequiredIndex {
                table: "orders".into(),
                columns: vec!["tenant_id".into(), "code".into()],
                unique: true,
                leading_only: false,
                where_clause: None,
            },
            SqlRequiredIndex {
                table: "orders".into(),
                columns: vec!["tenant_id".into(), "id".into()],
                unique: false,
                leading_only: true,
                where_clause: None,
            },
            SqlRequiredIndex {
                table: "orders".into(),
                columns: vec!["status".into()],
                unique: false,
                leading_only: false,
                where_clause: None,
            },
        ],
        ..SqlConfig::default()
    };

    // Full mode: V001 missing IF NOT EXISTS, V002 unqualified DELETE + DROP TABLE,
    // `orders.memo` implicit nullability & missing comment, missing `status` index.
    let full = run_sql(&cfg, &files, None, "tea-guard.yaml").unwrap();
    assert!(full.iter().any(|d| d.rule_id == "sql/missing-if-not-exists" && d.file.ends_with("V001__init.sql")));
    assert!(full.iter().any(|d| d.rule_id == "sql/unqualified-dml" && d.file.ends_with("V002__alter.sql")));
    assert!(full.iter().any(|d| d.rule_id == "sql/destructive-ddl" && d.file.ends_with("V002__alter.sql")));
    assert!(full.iter().any(|d| d.rule_id == "sql/implicit-nullability" && d.message.contains("memo")));
    assert!(full.iter().any(|d| d.rule_id == "sql/missing-column-comment" && d.message.contains("memo")));
    assert!(!full.iter().any(|d| d.rule_id == "sql/missing-primary-key"));
    assert!(!full.iter().any(|d| d.rule_id == "sql/missing-table-comment"));
    // Only `status` index is missing; `tenant_id, code` (exact unique) and `tenant_id, id` (leading) pass
    let missing_idx: Vec<&str> = full
        .iter()
        .filter(|d| d.rule_id == "sql/missing-index")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(missing_idx.len(), 1, "{missing_idx:?}");
    assert!(missing_idx[0].contains("status"), "{missing_idx:?}");

    // Diff mode where only V002 changed: V001's statement-level `missing-if-not-exists` is skipped,
    // while V002's destructive/unqualified rules and final schema invariants still fire.
    let mut baseline = DiffBaseline::default();
    baseline.changed_files.insert("migrations/V002__alter.sql".into());
    let diff = run_sql(&cfg, &files, Some(&baseline), "tea-guard.yaml").unwrap();
    assert!(!diff.iter().any(|d| d.rule_id == "sql/missing-if-not-exists"));
    assert!(diff.iter().any(|d| d.rule_id == "sql/destructive-ddl"));
    assert!(diff.iter().any(|d| d.rule_id == "sql/missing-index" && d.message.contains("status")));
}

#[test]
fn mysql_inline_comments_indexes_and_alter_drop_column_update_catalog() {
    let v1 = r#"
CREATE TABLE IF NOT EXISTS users (
    id BIGINT NOT NULL COMMENT 'User ID',
    email VARCHAR(255) NOT NULL COMMENT 'User email',
    PRIMARY KEY (id),
    UNIQUE KEY uk_email (email)
) COMMENT = 'Registered users';
"#;
    let v2 = r#"
ALTER TABLE users DROP COLUMN email;
"#;
    let files = vec![
        snap("db/01_create.sql", v1),
        snap("db/02_drop.sql", v2),
    ];
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Mysql,
        paths: vec!["db/*.sql".into()],
        forbid_destructive_ddl: true,
        require_if_not_exists: true,
        require_primary_key: true,
        require_explicit_nullability: true,
        require_table_comment: true,
        require_column_comment: true,
        required_indexes: vec![SqlRequiredIndex {
            table: "users".into(),
            columns: vec!["email".into()],
            unique: true,
            leading_only: false,
            where_clause: None,
        }],
        ..SqlConfig::default()
    };

    let diags = run_sql(&cfg, &files, None, "tea-guard.yaml").unwrap();
    assert!(diags.iter().any(|d| d.rule_id == "sql/destructive-ddl" && d.message.contains("DROP COLUMN email")));
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-index" && d.message.contains("email")));
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-table-comment"));
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-column-comment"));
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-primary-key"));
}

#[test]
fn sqlite_missing_pk_and_invalid_sql_reported_cleanly() {
    let files = vec![
        snap("sql/01_no_pk.sql", "CREATE TABLE IF NOT EXISTS logs (msg TEXT NOT NULL);"),
        snap("sql/02_bad.sql", "CREATE TABLE broken ("),
    ];
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Sqlite,
        paths: vec!["sql/*.sql".into()],
        require_primary_key: true,
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &files, None, "tea-guard.yaml").unwrap();
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-primary-key" && d.message.contains("logs")));
    assert!(diags.iter().any(|d| d.rule_id == "sql/parse-error" && d.file == "sql/02_bad.sql"));
}

const PG_SCHEMA_AND_LINES_V1: &str = concat!(
    "CREATE TABLE app.orders (\n",
    "  id BIGINT PRIMARY KEY,\n",
    "  tenant_id BIGINT NOT NULL,\n",
    "  code TEXT\n",
    ");\n",
    "CREATE INDEX idx_tenant ON app.orders (tenant_id);\n",
    "CREATE UNIQUE INDEX idx_partial ON app.orders (tenant_id, code) WHERE code IS NOT NULL;\n",
    "CREATE TABLE public.orders (id BIGINT PRIMARY KEY, tenant_id BIGINT NOT NULL);\n",
    "CREATE INDEX idx_tenant ON public.orders (tenant_id);\n",
    "CREATE TEMP TABLE orders (x INT);\n",
    "CREATE TABLE comp (a INT NOT NULL, b INT NOT NULL, PRIMARY KEY (a, b));\n",
);

const PG_SCHEMA_AND_LINES_V2: &str = concat!(
    "-- line 1 comment\n",
    "DROP INDEX public.idx_tenant;\n",
    "ALTER TABLE app.orders RENAME TO orders_v2;\n",
    "ALTER TABLE comp\n",
    "  DROP COLUMN a;\n",
    "DROP TABLE legacy_tbl;\n",
    "WITH c AS (SELECT 1) DELETE FROM orders;\n",
);

#[test]
fn sql_p1_regressions_spans_schemas_partial_indexes_pk_cleanup_temp_tables_and_cte_dml() {
    let files = vec![
        snap("m/01.sql", PG_SCHEMA_AND_LINES_V1),
        snap("m/02.sql", PG_SCHEMA_AND_LINES_V2),
    ];
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        forbid_destructive_ddl: true,
        forbid_unqualified_dml: true,
        require_primary_key: true,
        require_explicit_nullability: true,
        required_indexes: vec![
            SqlRequiredIndex {
                table: "app.orders_v2".into(),
                columns: vec!["tenant_id".into()],
                unique: false,
                leading_only: false,
                where_clause: None,
            },
            SqlRequiredIndex {
                table: "app.orders_v2".into(),
                columns: vec!["tenant_id".into(), "code".into()],
                unique: true,
                leading_only: false,
                where_clause: None,
            },
            SqlRequiredIndex {
                table: "public.orders".into(),
                columns: vec!["tenant_id".into()],
                unique: false,
                leading_only: false,
                where_clause: None,
            },
        ],
        ..SqlConfig::default()
    };

    let diags = run_sql(&cfg, &files, None, "tea-guard.yaml").unwrap();
    // P1-1: exact line numbers for column, DROP COLUMN op, and DROP TABLE
    assert!(diags.iter().any(|d| d.rule_id == "sql/implicit-nullability" && d.line == 4), "{diags:#?}");
    assert!(diags.iter().any(|d| d.rule_id == "sql/destructive-ddl" && d.message.contains("DROP COLUMN a") && d.line == 5), "{diags:#?}");
    assert!(diags.iter().any(|d| d.rule_id == "sql/destructive-ddl" && d.message.contains("DROP TABLE legacy_tbl") && d.line == 6), "{diags:#?}");
    // P1-2: `app.orders` renamed to `app.orders_v2` kept its schema & `idx_tenant` (not dropped by `DROP INDEX public.idx_tenant`)
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-index" && d.message.contains("app.orders_v2") && d.message.contains("(tenant_id)")), "{diags:#?}");
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-index" && d.message.contains("orders") && d.message.contains("(tenant_id)")), "{diags:#?}");
    // P1-3: partial unique index does NOT satisfy full-table unique index requirement
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-index" && d.message.contains("tenant_id, code")), "{diags:#?}");
    // P1-4: dropping part of composite PK marks `comp` as missing PK
    assert!(diags.iter().any(|d| d.rule_id == "sql/missing-primary-key" && d.message.contains("comp")), "{diags:#?}");
    // P1-6: `CREATE TEMP TABLE orders` neither fails PK/nullability nor overwrites `public.orders`
    assert!(!diags.iter().any(|d| d.rule_id == "sql/missing-primary-key" && d.message.contains("orders")), "{diags:#?}");
    // P2-3: CTE-wrapped DELETE without WHERE is caught
    assert!(diags.iter().any(|d| d.rule_id == "sql/unqualified-dml" && d.line == 7), "{diags:#?}");
}

#[test]
fn mysql_modify_and_change_column_update_nullability_comment_and_indexes() {
    let v1 = concat!(
        "CREATE TABLE IF NOT EXISTS items (\n",
        "  id BIGINT PRIMARY KEY COMMENT 'id',\n",
        "  code VARCHAR(32),\n",
        "  INDEX idx_code (code)\n",
        ") COMMENT 'items';\n",
    );
    let v2 = "ALTER TABLE items CHANGE COLUMN code item_code VARCHAR(64) NOT NULL COMMENT 'item code';\n";
    let files = vec![snap("m/01.sql", v1), snap("m/02.sql", v2)];
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Mysql,
        paths: vec!["m/*.sql".into()],
        require_primary_key: true,
        require_explicit_nullability: true,
        require_table_comment: true,
        require_column_comment: true,
        required_indexes: vec![SqlRequiredIndex {
            table: "items".into(),
            columns: vec!["item_code".into()],
            unique: false,
            leading_only: false,
            where_clause: None,
        }],
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &files, None, "tea-guard.yaml").unwrap();
    assert!(diags.is_empty(), "expected clean MySQL CHANGE COLUMN migration, got {diags:#?}");
}

const LIGHTWEIGHT_V1: &str = concat!(
    "CREATE TABLE nodes (id BIGINT PRIMARY KEY, parent_id BIGINT NULL REFERENCES nodes(id));\n",
    "CREATE TABLE alpha (\n",
    "  id BIGINT PRIMARY KEY, tenant_id BIGINT NOT NULL, beta_id BIGINT NULL,\n",
    "  amount INT NOT NULL CHECK (amount >= 0),\n",
    "  CONSTRAINT uq_alpha_t UNIQUE (tenant_id, id)\n",
    ");\n",
    "CREATE TABLE beta (\n",
    "  id BIGINT PRIMARY KEY, tenant_id BIGINT NOT NULL, alpha_id BIGINT NULL REFERENCES alpha(id),\n",
    "  CONSTRAINT chk_beta_id CHECK (id > 0),\n",
    "  CONSTRAINT fk_beta_comp FOREIGN KEY (tenant_id, alpha_id) REFERENCES alpha (tenant_id, id)\n",
    ");\n",
    "ALTER TABLE alpha ADD CONSTRAINT fk_alpha_beta FOREIGN KEY (beta_id) REFERENCES beta(id);\n",
    "CREATE TABLE audit_events (id BIGINT PRIMARY KEY, alpha_id BIGINT NULL REFERENCES alpha(id));\n",
);

#[test]
fn lightweight_db_rules_fk_cycles_checks_composite_and_forbidden_fks() {
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        forbid_fk_cycles: true,
        forbid_check_constraints: true,
        forbid_composite_foreign_keys: true,
        forbid_foreign_keys_on: vec!["audit_events".into()],
        ..SqlConfig::default()
    };
    let diags = run_sql(&cfg, &[snap("m/01.sql", LIGHTWEIGHT_V1)], None, "tea-guard.yaml").unwrap();
    let cycles: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "sql/fk-cycle")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    assert!(cycles[0].contains("alpha -> beta -> alpha"), "{cycles:?}");
    assert_eq!(diags.iter().filter(|d| d.rule_id == "sql/check-constraint").count(), 2, "{diags:#?}");
    assert!(diags.iter().any(|d| d.rule_id == "sql/composite-foreign-key" && d.message.contains("beta")));
    let forb: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "sql/forbidden-foreign-key")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(forb.len(), 1, "{forb:?}");
    assert!(forb[0].contains("audit_events"));

    let v2 = concat!(
        "ALTER TABLE alpha DROP CONSTRAINT fk_alpha_beta;\n",
        "ALTER TABLE beta DROP CONSTRAINT chk_beta_id;\n",
        "ALTER TABLE alpha DROP COLUMN amount;\n",
    );
    let after = run_sql(
        &cfg,
        &[snap("m/01.sql", LIGHTWEIGHT_V1), snap("m/02.sql", v2)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    assert!(!after.iter().any(|d| d.rule_id == "sql/fk-cycle"), "{after:#?}");
    assert!(!after.iter().any(|d| d.rule_id == "sql/check-constraint"), "{after:#?}");

    let all_cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["m/*.sql".into()],
        forbid_foreign_keys_on: vec!["*".into()],
        ..SqlConfig::default()
    };
    let all_diags = run_sql(&all_cfg, &[snap("m/01.sql", LIGHTWEIGHT_V1)], None, "tea-guard.yaml").unwrap();
    assert!(all_diags.iter().filter(|d| d.rule_id == "sql/forbidden-foreign-key").count() >= 5);
}

#[test]
fn include_column_rename_drop_and_pg_identity_rewrite_p2_fixes() {
    let v1 = concat!(
        "CREATE TABLE docs (id BIGINT PRIMARY KEY, owner_id BIGINT NOT NULL, payload TEXT, extra TEXT);\n",
        "CREATE INDEX idx_owner_inc ON docs (owner_id) INCLUDE (payload);\n",
        "CREATE INDEX idx_owner_extra ON docs (owner_id) INCLUDE (extra);\n",
    );
    let v2 = concat!(
        "SET lock_timeout = '5s';\n",
        "ALTER TABLE docs RENAME COLUMN payload TO body;\n",
        "ALTER TABLE docs DROP COLUMN extra;\n",
        "ALTER TABLE docs ADD COLUMN seq BIGINT GENERATED ALWAYS AS IDENTITY;\n",
    );
    let snap_sql = concat!(
        "CREATE TABLE docs (id BIGINT PRIMARY KEY, owner_id BIGINT NOT NULL, body TEXT, seq BIGINT);\n",
        "CREATE INDEX idx_owner_inc ON docs (owner_id) INCLUDE (body);\n",
    );
    let cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["db/*.sql".into()],
        forbid_table_rewrite_ddl: true,
        schema_snapshot: Some("db/schema.sql".into()),
        ..SqlConfig::default()
    };
    let diags = run_sql(
        &cfg,
        &[snap("db/01.sql", v1), snap("db/02.sql", v2), snap("db/schema.sql", snap_sql)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    // Only GENERATED ALWAYS AS IDENTITY triggers table-rewrite-ddl; snapshot matches renamed INCLUDE and pruned dropped INCLUDE!
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].rule_id, "sql/table-rewrite-ddl");
    assert!(diags[0].message.contains("seq"), "{diags:#?}");
    assert!(crate::config::parse_config_str("version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  forbid_foreign_keys_on: [\" \"]\n", None).is_err());
}

#[test]
fn review_p1_mysql_modify_preserves_check_table_check_drop_column_and_edge_cases() {
    // P1-1: MySQL MODIFY/CHANGE COLUMN preserves existing column CHECK constraints
    let m1 = "CREATE TABLE orders (id BIGINT PRIMARY KEY, amount INT NOT NULL CHECK (amount >= 0));";
    let m2 = "ALTER TABLE orders MODIFY COLUMN amount BIGINT NOT NULL;";
    let m3 = "ALTER TABLE orders CHANGE COLUMN amount total BIGINT NOT NULL;";
    let m_cfg = SqlConfig {
        dialect: SqlDialectKind::Mysql,
        paths: vec!["m/*.sql".into()],
        forbid_check_constraints: true,
        ..SqlConfig::default()
    };
    let m_diags = run_sql(
        &m_cfg,
        &[snap("m/01.sql", m1), snap("m/02.sql", m2), snap("m/03.sql", m3)],
        None,
        "tea-guard.yaml",
    )
    .unwrap();
    assert_eq!(m_diags.iter().filter(|d| d.rule_id == "sql/check-constraint").count(), 1, "{m_diags:#?}");

    // P1-2: Dropping a column (even after RENAME COLUMN) prunes table-level CHECK referencing it
    let p1 = concat!(
        "CREATE TABLE products (\n",
        "  id BIGINT PRIMARY KEY, discount INT NOT NULL,\n",
        "  CONSTRAINT chk_discount CHECK (discount >= 0)\n",
        ");\n",
    );
    let p2 = concat!(
        "ALTER TABLE products RENAME COLUMN discount TO rebate;\n",
        "ALTER TABLE products DROP COLUMN rebate;\n",
    );
    let p_cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["p/*.sql".into()],
        forbid_check_constraints: true,
        ..SqlConfig::default()
    };
    let p_diags = run_sql(&p_cfg, &[snap("p/01.sql", p1), snap("p/02.sql", p2)], None, "tea-guard.yaml").unwrap();
    assert!(p_diags.is_empty(), "table-level CHECK should be pruned on DROP COLUMN: {p_diags:#?}");

    // P2-4: GENERATED BY DEFAULT AS IDENTITY flagged, non-volatile default allowed, public. + RENAME TABLE for forbid_foreign_keys_on
    let g1 = concat!(
        "CREATE TABLE base (id BIGINT PRIMARY KEY);\n",
        "CREATE TABLE staging (id BIGINT PRIMARY KEY, base_id BIGINT REFERENCES base(id));\n",
    );
    let g2 = concat!(
        "SET lock_timeout = '5s';\n",
        "ALTER TABLE base ADD COLUMN seq BIGINT GENERATED BY DEFAULT AS IDENTITY;\n",
        "ALTER TABLE base ADD COLUMN tag TEXT NOT NULL DEFAULT 'ok';\n",
        "ALTER TABLE staging RENAME TO audit_events;\n",
    );
    let g_cfg = SqlConfig {
        dialect: SqlDialectKind::Postgresql,
        paths: vec!["g/*.sql".into()],
        forbid_table_rewrite_ddl: true,
        forbid_foreign_keys_on: vec!["public.audit_events".into()],
        ..SqlConfig::default()
    };
    let g_diags = run_sql(&g_cfg, &[snap("g/01.sql", g1), snap("g/02.sql", g2)], None, "tea-guard.yaml").unwrap();
    assert_eq!(g_diags.iter().filter(|d| d.rule_id == "sql/table-rewrite-ddl").count(), 1, "{g_diags:#?}");
    assert!(g_diags.iter().any(|d| d.rule_id == "sql/table-rewrite-ddl" && d.message.contains("seq")));
    assert_eq!(g_diags.iter().filter(|d| d.rule_id == "sql/forbidden-foreign-key").count(), 1, "{g_diags:#?}");
}
