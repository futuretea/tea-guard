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
