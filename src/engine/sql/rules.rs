use super::ast_util::{
    canonical_table_str, clean_ident_str, display_object_name, non_zero_line, parse_predicate_norm,
    stmt_start_line,
};
use super::catalog::{IndexState, SchemaCatalog};
use crate::config::{SqlConfig, SqlRequiredIndex};
use crate::model::{Diagnostic, EngineKind};
use sqlparser::ast::{AlterTableOperation, ObjectType, SetExpr, Spanned, Statement};

pub(super) fn check_statement_rules(
    file: &str,
    stmt: &Statement,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let line = stmt_start_line(stmt);
    if cfg.forbid_destructive_ddl {
        check_destructive_ddl(file, line, stmt, cfg, diags);
    }
    if cfg.forbid_unqualified_dml {
        check_unqualified_dml(file, line, stmt, cfg, diags);
    }
    if cfg.require_if_not_exists {
        check_if_not_exists(file, line, stmt, cfg, diags);
    }
}

fn check_destructive_ddl(
    file: &str,
    line: usize,
    stmt: &Statement,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    match stmt {
        Statement::Drop {
            object_type: ObjectType::Table,
            names,
            temporary: false,
            ..
        } => {
            let targets: Vec<String> = names.iter().map(display_object_name).collect();
            diags.push(
                Diagnostic::new(
                    "sql/destructive-ddl",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    format!("Destructive DDL `DROP TABLE {}` is forbidden", targets.join(", ")),
                )
                .with_hint("Use expand-and-contract migrations or add an explicit justified ignore."),
            );
        }
        Statement::Truncate(trunc) => {
            let targets: Vec<String> = trunc
                .table_names
                .iter()
                .map(|t| display_object_name(&t.name))
                .collect();
            diags.push(
                Diagnostic::new(
                    "sql/destructive-ddl",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    format!("Destructive DDL `TRUNCATE {}` is forbidden", targets.join(", ")),
                )
                .with_hint("Avoid truncating tables in migration scripts."),
            );
        }
        Statement::AlterTable(at) => {
            let table_disp = display_object_name(&at.name);
            for op in &at.operations {
                if let AlterTableOperation::DropColumn { column_names, .. } = op {
                    let op_line = non_zero_line(op.span()).unwrap_or(line);
                    let cols: Vec<&str> = column_names.iter().map(|c| c.value.as_str()).collect();
                    diags.push(
                        Diagnostic::new(
                            "sql/destructive-ddl",
                            EngineKind::Sql,
                            cfg.severity,
                            file,
                            op_line,
                            format!(
                                "Destructive DDL `ALTER TABLE {table_disp} DROP COLUMN {}` is forbidden",
                                cols.join(", ")
                            ),
                        )
                        .with_hint("Stop reading/writing the column in code before scheduling a governed drop."),
                    );
                }
            }
        }
        _ => {}
    }
}

fn check_unqualified_dml(
    file: &str,
    line: usize,
    stmt: &Statement,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    match stmt {
        Statement::Delete(del) if del.selection.is_none() => {
            diags.push(
                Diagnostic::new(
                    "sql/unqualified-dml",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    "`DELETE` statement is missing a `WHERE` clause",
                )
                .with_hint("Scope `DELETE` statements with an explicit `WHERE` predicate."),
            );
        }
        Statement::Update(upd) if upd.selection.is_none() => {
            diags.push(
                Diagnostic::new(
                    "sql/unqualified-dml",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    "`UPDATE` statement is missing a `WHERE` clause",
                )
                .with_hint("Scope `UPDATE` statements with an explicit `WHERE` predicate."),
            );
        }
        Statement::Query(q) => match q.body.as_ref() {
            SetExpr::Delete(inner) | SetExpr::Update(inner) => {
                check_unqualified_dml(file, stmt_start_line(inner).max(line), inner, cfg, diags);
            }
            _ => {}
        },
        _ => {}
    }
}

fn check_if_not_exists(
    file: &str,
    line: usize,
    stmt: &Statement,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    match stmt {
        Statement::CreateTable(ct) if !ct.if_not_exists && !ct.or_replace && !ct.temporary => {
            diags.push(
                Diagnostic::new(
                    "sql/missing-if-not-exists",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    format!(
                        "`CREATE TABLE {}` must include `IF NOT EXISTS`",
                        display_object_name(&ct.name)
                    ),
                )
                .with_hint("Use `CREATE TABLE IF NOT EXISTS ...` for idempotent migrations."),
            );
        }
        Statement::CreateIndex(ci) if !ci.if_not_exists => {
            let idx_name = ci
                .name
                .as_ref()
                .map(display_object_name)
                .unwrap_or_else(|| "<unnamed>".to_string());
            diags.push(
                Diagnostic::new(
                    "sql/missing-if-not-exists",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    format!(
                        "`CREATE INDEX {idx_name}` on '{}' must include `IF NOT EXISTS`",
                        display_object_name(&ci.table_name)
                    ),
                )
                .with_hint("Use `CREATE [UNIQUE] INDEX IF NOT EXISTS ...` for idempotent migrations."),
            );
        }
        _ => {}
    }
}

pub(super) fn check_catalog_rules(
    catalog: &SchemaCatalog,
    cfg: &SqlConfig,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    for table in catalog.tables.values() {
        if cfg.require_primary_key && !table.has_primary_key {
            diags.push(
                Diagnostic::new(
                    "sql/missing-primary-key",
                    EngineKind::Sql,
                    cfg.severity,
                    &table.defined_file,
                    table.defined_line,
                    format!("Table '{}' does not define a PRIMARY KEY", table.display_name),
                )
                .with_hint("Add a column-level or table-level `PRIMARY KEY` constraint."),
            );
        }
        if cfg.require_table_comment && !table.has_comment {
            diags.push(
                Diagnostic::new(
                    "sql/missing-table-comment",
                    EngineKind::Sql,
                    cfg.severity,
                    &table.defined_file,
                    table.defined_line,
                    format!("Table '{}' is missing a table comment", table.display_name),
                )
                .with_hint("Document the table with `COMMENT ON TABLE ...` (PostgreSQL) or `COMMENT '...'` (MySQL)."),
            );
        }
        for col in table.columns.values() {
            if cfg.require_explicit_nullability && !col.explicit_nullability && !col.is_primary_key
            {
                diags.push(
                    Diagnostic::new(
                        "sql/implicit-nullability",
                        EngineKind::Sql,
                        cfg.severity,
                        &col.defined_file,
                        col.defined_line,
                        format!(
                            "Column '{}.{}' must explicitly declare `NOT NULL` or `NULL`",
                            table.display_name, col.display_name
                        ),
                    )
                    .with_hint("Specify `NOT NULL` or `NULL` explicitly on every non-PK column."),
                );
            }
            if cfg.require_column_comment && !col.has_comment {
                diags.push(
                    Diagnostic::new(
                        "sql/missing-column-comment",
                        EngineKind::Sql,
                        cfg.severity,
                        &col.defined_file,
                        col.defined_line,
                        format!(
                            "Column '{}.{}' is missing a column comment",
                            table.display_name, col.display_name
                        ),
                    )
                    .with_hint("Document the column with `COMMENT ON COLUMN ...` (PostgreSQL) or inline `COMMENT '...'` (MySQL)."),
                );
            }
        }
    }

    check_required_indexes(catalog, cfg, config_file, diags);
}

fn check_required_indexes(
    catalog: &SchemaCatalog,
    cfg: &SqlConfig,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    for req in &cfg.required_indexes {
        let tkey = canonical_table_str(&req.table);
        let want: Vec<String> = req.columns.iter().map(|c| clean_ident_str(c)).collect();
        let want_pred = req
            .where_clause
            .as_deref()
            .and_then(|raw| parse_predicate_norm(cfg.dialect, raw));
        let kind_label = if req.unique { "unique index" } else { "index" };
        let mode_label = if req.leading_only { "leading columns" } else { "columns" };
        let where_suffix = req
            .where_clause
            .as_deref()
            .map(|w| format!(" WHERE {w}"))
            .unwrap_or_default();

        let Some(table) = catalog.tables.get(&tkey) else {
            diags.push(
                Diagnostic::new(
                    "sql/missing-index",
                    EngineKind::Sql,
                    cfg.severity,
                    config_file,
                    0,
                    format!(
                        "Required {kind_label} on '{}({}){where_suffix}' ({mode_label}) cannot be satisfied because table '{}' is not defined in scanned SQL files",
                        req.table,
                        req.columns.join(", "),
                        req.table
                    ),
                )
                .with_hint("Ensure the table DDL is included in `sql.paths` and defines the required index."),
            );
            continue;
        };

        if !table
            .indexes
            .iter()
            .any(|idx| index_satisfies(idx, req, &want, want_pred.as_deref()))
        {
            diags.push(
                Diagnostic::new(
                    "sql/missing-index",
                    EngineKind::Sql,
                    cfg.severity,
                    &table.defined_file,
                    table.defined_line,
                    format!(
                        "Table '{}' is missing required {kind_label} on ({}){where_suffix} ({mode_label})",
                        table.display_name,
                        req.columns.join(", ")
                    ),
                )
                .with_hint(format!(
                    "Add a {} covering ({}){where_suffix} to table '{}'.",
                    kind_label,
                    req.columns.join(", "),
                    table.display_name
                )),
            );
        }
    }
}

fn index_satisfies(
    idx: &IndexState,
    req: &SqlRequiredIndex,
    want: &[String],
    want_pred: Option<&str>,
) -> bool {
    match want_pred {
        Some(expected) => {
            if idx.predicate_norm.as_deref() != Some(expected) {
                return false;
            }
        }
        None => {
            if idx.is_partial {
                return false;
            }
        }
    }
    if req.unique && !idx.unique {
        return false;
    }
    if req.leading_only {
        idx.columns.len() >= want.len() && idx.columns[..want.len()] == want[..]
    } else {
        idx.columns.as_slice() == want
    }
}
