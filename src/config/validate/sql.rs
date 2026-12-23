use crate::config::schema::{validate_globs, SqlConfig, SqlDialectKind};
use crate::model::{normalize_rel_path, AppError};
use sqlparser::ast::{GroupByExpr, SetExpr, Statement};
use sqlparser::dialect::{
    Dialect, GenericDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;

pub(crate) fn validate_sql(cfg: &SqlConfig) -> Result<(), AppError> {
    validate_globs("sql.paths", &cfg.paths)?;
    validate_globs("sql.exclude", &cfg.exclude)?;
    validate_required_indexes(cfg)?;
    validate_forbid_foreign_keys_on(cfg)?;
    validate_multi_tenant(cfg)?;
    validate_schema_snapshot(cfg)?;
    validate_migration_limits(cfg)?;
    validate_dialect_rules(cfg)?;
    Ok(())
}

fn validate_migration_limits(cfg: &SqlConfig) -> Result<(), AppError> {
    if cfg.max_altered_tables_per_migration == Some(0) {
        return Err(AppError::Config(
            "`sql.max_altered_tables_per_migration` must be at least 1".into(),
        ));
    }
    if let Some(raw) = &cfg.min_version {
        if crate::config::schema::sql::parse_sql_version_segments(raw).is_none() {
            return Err(AppError::Config(format!(
                "`sql.min_version` must be a valid numeric version (e.g. '114' or '2026.01'): '{raw}'"
            )));
        }
    }
    Ok(())
}

fn validate_forbid_foreign_keys_on(cfg: &SqlConfig) -> Result<(), AppError> {
    for (i, tbl) in cfg.forbid_foreign_keys_on.iter().enumerate() {
        if tbl.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`sql.forbid_foreign_keys_on[{i}]` must not be empty"
            )));
        }
    }
    Ok(())
}

fn validate_required_indexes(cfg: &SqlConfig) -> Result<(), AppError> {
    for (i, idx) in cfg.required_indexes.iter().enumerate() {
        if idx.table.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`sql.required_indexes[{i}].table` must not be empty"
            )));
        }
        if idx.columns.is_empty() {
            return Err(AppError::Config(format!(
                "`sql.required_indexes[{i}].columns` (table '{}') must not be empty",
                idx.table
            )));
        }
        if idx.unique && idx.leading_only {
            return Err(AppError::Config(format!(
                "`sql.required_indexes[{i}]` (table '{}') cannot combine `unique: true` with `leading_only: true` (a prefix of a composite unique index does not guarantee prefix uniqueness)",
                idx.table
            )));
        }
        for (j, col) in idx.columns.iter().enumerate() {
            if col.trim().is_empty() {
                return Err(AppError::Config(format!(
                    "`sql.required_indexes[{i}].columns[{j}]` must not be empty"
                )));
            }
        }
        if let Some(where_raw) = &idx.where_clause {
            validate_where_clause(cfg.dialect, i, where_raw)?;
        }
    }
    Ok(())
}

fn validate_where_clause(
    dialect: SqlDialectKind,
    index: usize,
    raw: &str,
) -> Result<(), AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Config(format!(
            "`sql.required_indexes[{index}].where_clause` must not be empty when specified"
        )));
    }
    let d: Box<dyn Dialect> = match dialect {
        SqlDialectKind::Generic => Box::new(GenericDialect {}),
        SqlDialectKind::Postgresql => Box::new(PostgreSqlDialect {}),
        SqlDialectKind::Mysql => Box::new(MySqlDialect {}),
        SqlDialectKind::Sqlite => Box::new(SQLiteDialect {}),
    };
    let probe = format!("SELECT 1 WHERE {trimmed}");
    let stmts = Parser::parse_sql(d.as_ref(), &probe).map_err(|e| {
        AppError::Config(format!(
            "invalid SQL predicate in `sql.required_indexes[{index}].where_clause`: {e}"
        ))
    })?;
    let valid_single_where = stmts.len() == 1
        && matches!(
            &stmts[0],
            Statement::Query(q)
                if q.with.is_none()
                    && q.order_by.is_none()
                    && q.limit_clause.is_none()
                    && q.fetch.is_none()
                    && q.locks.is_empty()
                    && matches!(
                        q.body.as_ref(),
                        SetExpr::Select(s)
                            if s.selection.is_some()
                                && s.having.is_none()
                                && matches!(
                                    &s.group_by,
                                    GroupByExpr::Expressions(v, m) if v.is_empty() && m.is_empty()
                                )
                    )
        );
    if !valid_single_where {
        return Err(AppError::Config(format!(
            "`sql.required_indexes[{index}].where_clause` must be a single boolean predicate expression"
        )));
    }
    Ok(())
}

fn validate_multi_tenant(cfg: &SqlConfig) -> Result<(), AppError> {
    let Some(mt) = &cfg.multi_tenant else {
        return Ok(());
    };
    if mt.column.trim().is_empty() {
        return Err(AppError::Config(
            "`sql.multi_tenant.column` must not be empty".into(),
        ));
    }
    for (i, tbl) in mt.exclude_tables.iter().enumerate() {
        if tbl.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`sql.multi_tenant.exclude_tables[{i}]` must not be empty"
            )));
        }
    }
    Ok(())
}

fn validate_schema_snapshot(cfg: &SqlConfig) -> Result<(), AppError> {
    let Some(raw) = &cfg.schema_snapshot else {
        return Ok(());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Config(
            "`sql.schema_snapshot` must not be empty when specified".into(),
        ));
    }
    let norm = trimmed.replace('\\', "/");
    let has_drive = norm.as_bytes().get(1) == Some(&b':');
    if norm.starts_with('/')
        || has_drive
        || norm.split('/').any(|s| s == "..")
        || normalize_rel_path(&norm).is_empty()
    {
        return Err(AppError::Config(format!(
            "`sql.schema_snapshot` must be a repository-relative file path without `..`: '{raw}'"
        )));
    }
    Ok(())
}

fn validate_dialect_rules(cfg: &SqlConfig) -> Result<(), AppError> {
    let pg_rules = [
        ("implicit_transaction", cfg.implicit_transaction),
        ("require_concurrent_index", cfg.require_concurrent_index),
        ("require_concurrent_drop_index", cfg.require_concurrent_drop_index),
        (
            "require_single_statement_concurrent_index",
            cfg.require_single_statement_concurrent_index,
        ),
        ("require_lock_timeout", cfg.require_lock_timeout),
        ("require_statement_timeout", cfg.require_statement_timeout),
        ("require_not_valid_constraints", cfg.require_not_valid_constraints),
        ("forbid_table_rewrite_ddl", cfg.forbid_table_rewrite_ddl),
        ("require_timestamptz", cfg.require_timestamptz),
    ];
    for (name, enabled) in pg_rules {
        if enabled && cfg.dialect != SqlDialectKind::Postgresql {
            return Err(AppError::Config(format!(
                "`sql.{name}` requires `sql.dialect: postgresql` (current dialect: {:?})",
                cfg.dialect
            )));
        }
    }
    if cfg.require_utf8mb4 && cfg.dialect != SqlDialectKind::Mysql {
        return Err(AppError::Config(format!(
            "`sql.require_utf8mb4` requires `sql.dialect: mysql` (current dialect: {:?})",
            cfg.dialect
        )));
    }
    if cfg.require_strict_tables && cfg.dialect != SqlDialectKind::Sqlite {
        return Err(AppError::Config(format!(
            "`sql.require_strict_tables` requires `sql.dialect: sqlite` (current dialect: {:?})",
            cfg.dialect
        )));
    }
    Ok(())
}
