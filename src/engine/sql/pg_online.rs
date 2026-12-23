use super::ast_util::{
    canonical_table_name, display_object_name, non_zero_line, object_name_parts,
    stmt_start_line, unwrap_data_type, ParsedSqlFile,
};
use super::migration::FileMigrationState;
use crate::config::SqlConfig;
use crate::model::{Diagnostic, EngineKind};
use sqlparser::ast::{
    AlterTableOperation, ColumnDef, ColumnOption, CreateIndex, DataType, Expr, FunctionArg,
    FunctionArgExpr, FunctionArguments, GeneratedAs, GeneratedExpressionMode, ObjectType, Spanned,
    Statement, TableConstraint,
};

pub(super) fn check_pg_online_ddl(
    file: &str,
    line: usize,
    stmt: &Statement,
    state: &FileMigrationState,
    is_concurrent_drop: bool,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    match stmt {
        Statement::CreateIndex(ci) if cfg.require_concurrent_index => {
            check_pg_concurrent_index(file, line, ci, state, cfg, diags);
        }
        Statement::Drop {
            object_type: ObjectType::Index,
            names,
            ..
        } if cfg.require_concurrent_drop_index => {
            check_pg_concurrent_drop_index(file, line, names, state, is_concurrent_drop, cfg, diags);
        }
        Statement::AlterTable(at) => {
            let tkey = canonical_table_name(&at.name);
            if state.was_created_in_file(&tkey) {
                return;
            }
            let table_disp = display_object_name(&at.name);
            if cfg.require_lock_timeout && !state.has_lock_timeout() {
                diags.push(
                    Diagnostic::new(
                        "sql/missing-lock-timeout",
                        EngineKind::Sql,
                        cfg.severity,
                        file,
                        line,
                        format!(
                            "`ALTER TABLE {table_disp}` on an existing table requires `SET lock_timeout` beforehand"
                        ),
                    )
                    .with_hint("Add `SET lock_timeout = '5s';` (or `SET LOCAL lock_timeout = '5s';` inside a transaction) before altering existing tables."),
                );
            }
            if cfg.require_statement_timeout && !state.has_statement_timeout() {
                diags.push(
                    Diagnostic::new(
                        "sql/missing-statement-timeout",
                        EngineKind::Sql,
                        cfg.severity,
                        file,
                        line,
                        format!(
                            "`ALTER TABLE {table_disp}` on an existing table requires `SET statement_timeout` beforehand"
                        ),
                    )
                    .with_hint("Add `SET statement_timeout = '10s';` (or `SET LOCAL statement_timeout = '10s';` inside a transaction) before altering existing tables."),
                );
            }
            for op in &at.operations {
                let op_line = non_zero_line(op.span()).unwrap_or(line);
                if cfg.require_not_valid_constraints {
                    check_pg_not_valid(file, op_line, &table_disp, op, cfg, diags);
                }
                if cfg.forbid_table_rewrite_ddl {
                    check_pg_table_rewrite(file, op_line, &table_disp, op, cfg, diags);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn check_single_statement_concurrent_index(
    file: &str,
    parsed: &ParsedSqlFile,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if !cfg.require_single_statement_concurrent_index || parsed.total_statements() <= 1 {
        return;
    }
    let mut drop_idx_ord = 0usize;
    let first_line = parsed.statements.iter().find_map(|stmt| match stmt {
        Statement::CreateIndex(ci) if ci.concurrently => Some(stmt_start_line(stmt)),
        Statement::Drop {
            object_type: ObjectType::Index,
            ..
        } => {
            let ord = drop_idx_ord;
            drop_idx_ord += 1;
            parsed
                .is_concurrent_drop_index_ordinal(ord)
                .then(|| stmt_start_line(stmt))
        }
        _ => None,
    });
    if let Some(line) = first_line {
        diags.push(
            Diagnostic::new(
                "sql/concurrent-not-single-statement",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!(
                    "`CONCURRENTLY` index DDL in '{file}' is combined with {} statements; each concurrent index operation must live in its own single-statement migration file",
                    parsed.total_statements()
                ),
            )
            .with_hint("Move `CREATE/DROP INDEX CONCURRENTLY` into a dedicated single-statement migration file."),
        );
    }
}

fn check_pg_concurrent_drop_index(
    file: &str,
    line: usize,
    names: &[sqlparser::ast::ObjectName],
    state: &FileMigrationState,
    is_concurrent_drop: bool,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if is_concurrent_drop {
        return;
    }
    let drops_existing = names
        .iter()
        .any(|n| !state.was_index_created_in_file(&canonical_table_name(n)));
    if !drops_existing {
        return;
    }
    let targets: Vec<String> = names.iter().map(display_object_name).collect();
    diags.push(
        Diagnostic::new(
            "sql/non-concurrent-drop-index",
            EngineKind::Sql,
            cfg.severity,
            file,
            line,
            format!(
                "`DROP INDEX {}` on an existing index must use `CONCURRENTLY` to avoid blocking reads and writes",
                targets.join(", ")
            ),
        )
        .with_hint("Use `DROP INDEX CONCURRENTLY [IF EXISTS] ...` in its own non-transactional migration."),
    );
}

pub(super) fn check_max_altered_tables(
    file: &str,
    line: usize,
    stmt: &Statement,
    state: &mut FileMigrationState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let Statement::AlterTable(at) = stmt else {
        return;
    };
    let tkey = canonical_table_name(&at.name);
    if tkey.is_empty() || state.was_created_in_file(&tkey) {
        return;
    }
    let (newly_added, count) = state.record_altered_table(tkey);
    let Some(limit) = cfg.max_altered_tables_per_migration else {
        return;
    };
    if newly_added && count > limit {
        let table_disp = display_object_name(&at.name);
        diags.push(
            Diagnostic::new(
                "sql/multi-table-alter",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!(
                    "`ALTER TABLE {table_disp}` exceeds the limit of {limit} existing table(s) altered per migration file ({count} tables locked)"
                ),
            )
            .with_hint("Split `ALTER TABLE` statements across separate migration files so waiting on one table never holds locks on another."),
        );
    }
}

fn check_pg_concurrent_index(
    file: &str,
    line: usize,
    ci: &CreateIndex,
    state: &FileMigrationState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let tkey = canonical_table_name(&ci.table_name);
    if ci.concurrently || state.was_created_in_file(&tkey) {
        return;
    }
    diags.push(
        Diagnostic::new(
            "sql/non-concurrent-index",
            EngineKind::Sql,
            cfg.severity,
            file,
            line,
            format!(
                "`CREATE INDEX` on existing table '{}' must use `CONCURRENTLY` to avoid blocking writes",
                display_object_name(&ci.table_name)
            ),
        )
        .with_hint("Use `CREATE [UNIQUE] INDEX CONCURRENTLY ...` outside a transaction block."),
    );
}

fn check_pg_not_valid(
    file: &str,
    line: usize,
    table_disp: &str,
    op: &AlterTableOperation,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let AlterTableOperation::AddConstraint {
        constraint,
        not_valid: false,
    } = op
    else {
        return;
    };
    if !matches!(
        constraint,
        TableConstraint::Check(_) | TableConstraint::ForeignKey(_)
    ) {
        return;
    }
    diags.push(
        Diagnostic::new(
            "sql/missing-not-valid",
            EngineKind::Sql,
            cfg.severity,
            file,
            line,
            format!(
                "`ALTER TABLE {table_disp} ADD CONSTRAINT` (CHECK/FOREIGN KEY) on an existing table must use `NOT VALID`"
            ),
        )
        .with_hint("Add the constraint with `NOT VALID` first, then run `ALTER TABLE ... VALIDATE CONSTRAINT ...`."),
    );
}

fn rewrite_diag(
    cfg: &SqlConfig,
    file: &str,
    line: usize,
    msg: String,
    hint: &str,
) -> Diagnostic {
    Diagnostic::new("sql/table-rewrite-ddl", EngineKind::Sql, cfg.severity, file, line, msg)
        .with_hint(hint)
}

fn check_pg_table_rewrite(
    file: &str,
    line: usize,
    table_disp: &str,
    op: &AlterTableOperation,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let AlterTableOperation::AddColumn { column_def, .. } = op else {
        return;
    };
    let col = &column_def.name.value;
    if is_pg_serial_type(&column_def.data_type) || has_identity_generation(column_def) {
        diags.push(rewrite_diag(
            cfg,
            file,
            line,
            format!("`ALTER TABLE {table_disp} ADD COLUMN {col}` uses a sequence-backed `SERIAL`/`IDENTITY` column, forcing a full table rewrite"),
            "Add a nullable integer column, backfill in batches, and attach a sequence/identity afterwards.",
        ));
        return;
    }
    if has_stored_generated_expr(column_def) {
        diags.push(rewrite_diag(
            cfg,
            file,
            line,
            format!("`ALTER TABLE {table_disp} ADD COLUMN {col} GENERATED ... STORED` forces a full table rewrite"),
            "Compute the value in queries/views or add a nullable column and backfill in batches.",
        ));
        return;
    }
    let default_expr = column_def.options.iter().find_map(|o| match &o.option {
        ColumnOption::Default(e) => Some(e),
        _ => None,
    });
    if let Some(expr) = default_expr {
        if expr_has_volatile_pg_call(expr) {
            diags.push(rewrite_diag(
                cfg,
                file,
                line,
                format!("`ALTER TABLE {table_disp} ADD COLUMN {col}` uses a volatile `DEFAULT`, forcing a full table rewrite"),
                "Add the column without a volatile default, backfill in batches, then set default/NOT NULL.",
            ));
        }
        return;
    }
    let is_not_null = column_def
        .options
        .iter()
        .any(|o| matches!(o.option, ColumnOption::NotNull | ColumnOption::PrimaryKey(_)));
    if is_not_null {
        diags.push(rewrite_diag(
            cfg,
            file,
            line,
            format!("`ALTER TABLE {table_disp} ADD COLUMN {col} NOT NULL` without `DEFAULT` fails on non-empty tables"),
            "Add a non-volatile `DEFAULT` (PG 11+ fast default) or add as nullable, backfill, then add `NOT NULL`.",
        ));
    }
}

fn is_pg_serial_type(dt: &DataType) -> bool {
    match unwrap_data_type(dt) {
        DataType::Custom(name, mods) if mods.is_empty() => {
            let parts = object_name_parts(name);
            parts.len() == 1
                && matches!(
                    parts[0].as_str(),
                    "serial" | "smallserial" | "bigserial" | "serial2" | "serial4" | "serial8"
                )
        }
        _ => false,
    }
}

fn has_identity_generation(col: &ColumnDef) -> bool {
    col.options.iter().any(|o| {
        matches!(
            &o.option,
            ColumnOption::Generated {
                generated_as: GeneratedAs::Always | GeneratedAs::ByDefault,
                generation_expr: None,
                ..
            }
        )
    })
}

fn has_stored_generated_expr(col: &ColumnDef) -> bool {
    col.options.iter().any(|o| {
        matches!(
            &o.option,
            ColumnOption::Generated {
                generation_expr: Some(_),
                generation_expr_mode: Some(GeneratedExpressionMode::Stored) | None,
                ..
            }
        )
    })
}

fn expr_has_volatile_pg_call(expr: &Expr) -> bool {
    const VOLATILE_FNS: &[&str] = &[
        "random",
        "gen_random_uuid",
        "uuid_generate_v4",
        "uuid_generate_v1",
        "uuid_generate_v1mc",
        "clock_timestamp",
        "timeofday",
        "nextval",
        "txid_current",
        "pg_current_xact_id",
    ];
    match expr {
        Expr::Function(f) => {
            let name = object_name_parts(&f.name)
                .last()
                .cloned()
                .unwrap_or_default();
            if VOLATILE_FNS.contains(&name.as_str()) {
                return true;
            }
            if let FunctionArguments::List(list) = &f.args {
                return list.args.iter().any(|arg| match arg {
                    FunctionArg::Unnamed(FunctionArgExpr::Expr(e))
                    | FunctionArg::Named {
                        arg: FunctionArgExpr::Expr(e),
                        ..
                    } => expr_has_volatile_pg_call(e),
                    _ => false,
                });
            }
            false
        }
        Expr::Nested(e) | Expr::UnaryOp { expr: e, .. } | Expr::Cast { expr: e, .. } => {
            expr_has_volatile_pg_call(e)
        }
        Expr::BinaryOp { left, right, .. } => {
            expr_has_volatile_pg_call(left) || expr_has_volatile_pg_call(right)
        }
        _ => false,
    }
}
