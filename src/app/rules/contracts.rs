use super::InventoryBuilder;
use crate::config::{EffectiveConfig, EmptyRuleAction};
use crate::model::{EngineKind, Severity};

pub(super) fn collect_contract_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    for cc in &cfg.co_change {
        b.push(
            format!("co-change/{}", cc.id),
            EngineKind::CoChange,
            cc.severity,
            true,
            "configured",
            cc.message.clone(),
            vec![format!("when={:?} require={:?}", cc.when, cc.require)],
        );
    }
    for m in &cfg.sync.mirrors {
        b.push(
            format!("sync/mirror/{}", m.name),
            EngineKind::Sync,
            m.severity,
            true,
            "configured",
            format!("Mirror `{}` -> `{}`", m.source, m.target),
            vec![],
        );
    }
    for kp in &cfg.sync.key_parity {
        b.push(
            format!("sync/key-parity/{}", kp.name),
            EngineKind::Sync,
            kp.severity,
            true,
            "configured",
            format!("Key parity against `{}`", kp.base),
            vec![format!("targets={:?}", kp.targets)],
        );
    }
    collect_openapi_rules(cfg, b);
    collect_sql_rules(cfg, b);
    collect_class_rules(cfg, b);
    for p in &cfg.plugins {
        b.push(
            format!("plugin/{}", p.id),
            EngineKind::Plugin,
            Severity::Error,
            true,
            "configured",
            format!("External plugin `{}` ({})", p.argv.join(" "), p.protocol.as_str()),
            vec![format!("timeout_ms={}", p.timeout_ms)],
        );
    }
}

fn collect_openapi_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    let oa = &cfg.openapi;
    if !oa.is_active() {
        return;
    }
    let any_tags = !oa.allowed_tags.is_empty()
        || oa
            .groups
            .iter()
            .any(|g| g.allowed_tags.as_ref().is_some_and(|t| !t.is_empty()));
    let any_sec = oa.require_security
        || oa.groups.iter().any(|g| g.require_security == Some(true));
    let any_env = !oa.require_response_envelope.is_empty()
        || oa
            .groups
            .iter()
            .any(|g| g.require_response_envelope.as_ref().is_some_and(|e| !e.is_empty()));

    let rules: &[(bool, &str, &str)] = &[
        (true, "openapi/invalid-spec", "OpenAPI 3.0/3.1 document structure validation"),
        (true, "openapi/broken-ref", "Resolve repository-local `$ref` targets"),
        (true, "openapi/duplicate-operation-id", "Require unique `operationId` across specs"),
        (oa.forbid_remote_refs, "openapi/remote-ref", "Forbid external HTTP/HTTPS `$ref` URLs"),
        (oa.forbid_route_overlap, "openapi/route-overlap", "Forbid duplicate HTTP method + route patterns"),
        (oa.require_operation_id, "openapi/missing-operation-id", "Require `operationId` on every operation"),
        (any_tags, "openapi/invalid-tag", "Restrict operation tags to configured `allowed_tags`"),
        (any_sec, "openapi/missing-security", "Require non-empty `security` schemes on operations"),
        (oa.require_explicit_response_fields, "openapi/implicit-response-fields", "Forbid untyped or implicit response object schemas"),
        (!oa.require_enum_parameters.is_empty(), "openapi/non-enum-parameter", "Require explicit `enum` values on selected parameters"),
        (any_env, "openapi/missing-response-envelope", "Require standard response envelope fields"),
    ];
    for &(enabled, rid, summary) in rules {
        if enabled {
            b.push(rid, EngineKind::OpenApi, oa.severity, true, "configured", summary, vec![]);
        }
    }
}

fn collect_sql_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    let sql = &cfg.sql;
    if !sql.is_active() {
        return;
    }
    let detail = vec![format!("dialect={:?} paths={:?}", sql.dialect, sql.paths)];
    let rules: &[(bool, &str, &str)] = &[
        (true, "sql/parse-error", "Parse SQL DDL & migration files cleanly"),
        (sql.forbid_destructive_ddl, "sql/destructive-ddl", "Forbid destructive DROP/TRUNCATE statements"),
        (sql.forbid_unqualified_dml, "sql/unqualified-dml", "Forbid UPDATE/DELETE without WHERE clause"),
        (sql.require_if_not_exists, "sql/missing-if-not-exists", "Require IF NOT EXISTS on CREATE statements"),
        (sql.require_primary_key, "sql/missing-primary-key", "Require PRIMARY KEY on every table"),
        (sql.require_explicit_nullability, "sql/implicit-nullability", "Require explicit NULL / NOT NULL on columns"),
        (sql.require_table_comment, "sql/missing-table-comment", "Require table comments"),
        (sql.require_column_comment, "sql/missing-column-comment", "Require column comments"),
        (!sql.required_indexes.is_empty(), "sql/missing-index", "Require configured indexes on tables"),
        (sql.check_foreign_key_integrity, "sql/invalid-fk-target", "Verify foreign keys reference existing unique/PK columns"),
        (sql.check_foreign_key_integrity, "sql/invalid-fk-set-null", "Forbid ON DELETE/UPDATE SET NULL on NOT NULL FK columns"),
        (sql.require_foreign_key_index, "sql/missing-fk-index", "Require supporting indexes on foreign key columns"),
        (sql.forbid_cascade_delete, "sql/cascade-delete", "Forbid ON DELETE CASCADE foreign keys"),
        (sql.forbid_cascade_update, "sql/cascade-update", "Forbid ON UPDATE CASCADE foreign keys"),
        (sql.forbid_redundant_indexes, "sql/redundant-index", "Detect redundant left-prefix indexes"),
        (sql.forbid_fk_cycles, "sql/fk-cycle", "Forbid circular foreign key dependency graphs"),
        (sql.forbid_check_constraints, "sql/check-constraint", "Forbid SQL CHECK constraints"),
        (sql.forbid_composite_foreign_keys, "sql/composite-foreign-key", "Forbid multi-column composite foreign keys"),
        (!sql.forbid_foreign_keys_on.is_empty(), "sql/forbidden-foreign-key", "Forbid foreign keys on protected tables"),
        (sql.multi_tenant.is_some(), "sql/missing-tenant-column", "Require multi-tenant discriminator column"),
        (sql.multi_tenant.is_some(), "sql/tenant-unscoped-unique", "Require tenant column in unique indexes"),
        (sql.forbid_modify_existing_migrations, "sql/modified-migration", "Forbid editing previously committed migrations"),
        (sql.forbid_duplicate_migration_versions, "sql/duplicate-migration-version", "Forbid duplicate migration version prefixes"),
        (sql.require_down_migration, "sql/missing-down-migration", "Require companion down migration files"),
        (sql.check_transaction_safety, "sql/concurrent-in-transaction", "Forbid CONCURRENTLY inside explicit/implicit transactions"),
        (sql.check_transaction_safety, "sql/ddl-dml-mixed-transaction", "Forbid mixing DDL and DML in unsafe transactions"),
        (sql.require_concurrent_index, "sql/non-concurrent-index", "Require CREATE INDEX CONCURRENTLY"),
        (sql.require_concurrent_drop_index, "sql/non-concurrent-drop-index", "Require DROP INDEX CONCURRENTLY"),
        (sql.require_single_statement_concurrent_index, "sql/concurrent-not-single-statement", "Require CONCURRENTLY index in its own file"),
        (sql.require_lock_timeout, "sql/missing-lock-timeout", "Require lock_timeout before locking DDL"),
        (sql.require_statement_timeout, "sql/missing-statement-timeout", "Require statement_timeout before migrations"),
        (sql.max_altered_tables_per_migration.is_some(), "sql/multi-table-alter", "Cap distinct altered tables per migration"),
        (sql.require_not_valid_constraints, "sql/missing-not-valid", "Require NOT VALID on new CHECK/FK constraints"),
        (sql.forbid_table_rewrite_ddl, "sql/table-rewrite-ddl", "Forbid full-table-rewrite ALTER statements"),
        (sql.require_utf8mb4, "sql/legacy-utf8-charset", "Require utf8mb4 charset in MySQL DDL"),
        (sql.require_strict_tables, "sql/non-strict-table", "Require STRICT on SQLite tables"),
        (sql.require_strict_tables, "sql/invalid-strict-type", "Validate SQLite STRICT column types"),
        (sql.forbid_float_types, "sql/float-type", "Forbid imprecise FLOAT/DOUBLE column types"),
        (sql.require_timestamptz, "sql/timestamp-without-tz", "Require timezone-aware TIMESTAMP types"),
        (sql.schema_snapshot.is_some(), "sql/schema-drift", "Check replayed migration state against schema_snapshot"),
    ];
    for &(enabled, rid, summary) in rules {
        if enabled {
            b.push(rid, EngineKind::Sql, sql.severity, true, "configured", summary, detail.clone());
        }
    }
}

fn collect_class_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    let cls = &cfg.class;
    if !cls.is_active() {
        return;
    }
    let strict_bytecode =
        cls.require_bytecode || cfg.governance.on_empty_rule == EmptyRuleAction::Error;
    let integrity: &[(&str, &str)] = &[
        ("class/invalid-classfile", "Validate JVM `.class` bytecode parsing"),
        ("class/missing-bytecode", "Verify compiled JVM bytecode exists when required"),
        ("class/stale-bytecode", "Detect `.class` files older than JVM sources"),
    ];
    for &(rid, summary) in integrity {
        b.push(rid, EngineKind::Class, cls.severity, !strict_bytecode, "configured", summary, vec![]);
    }
    let builtins: &[(bool, &str, &str)] = &[
        (cls.forbid_reflection, "class/forbid-reflection", "Forbid java.lang.reflect / Class.forName usage in bytecode"),
        (cls.forbid_field_injection, "class/forbid-field-injection", "Forbid field-level DI annotations (@Autowired/@Inject)"),
        (cls.forbid_package_cycles, "class/forbid-package-cycles", "Forbid circular JVM package dependencies"),
    ];
    for &(enabled, rid, summary) in builtins {
        if enabled {
            b.push(rid, EngineKind::Class, cls.severity, true, "configured", summary, vec![]);
        }
    }
    for rule in &cls.rules {
        let summary = rule
            .description
            .clone()
            .unwrap_or_else(|| format!("Custom JVM bytecode rule '{}'", rule.id));
        b.push(
            format!("class/{}", rule.id),
            EngineKind::Class,
            rule.severity.unwrap_or(cls.severity),
            true,
            "configured",
            summary,
            vec![],
        );
    }
}
