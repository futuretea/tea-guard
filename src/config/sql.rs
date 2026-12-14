use super::types::default_error_severity;
use super::validate::validate_globs;
use crate::model::{normalize_rel_path, AppError, Severity};
use serde::{Deserialize, Serialize};
use sqlparser::ast::{GroupByExpr, SetExpr, Statement};
use sqlparser::dialect::{
    Dialect, GenericDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SqlDialectKind {
    #[default]
    Generic,
    Postgresql,
    Mysql,
    Sqlite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SqlPresetKind {
    Safe,
    Recommended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SqlRequiredIndex {
    pub table: String,
    pub columns: Vec<String>,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub leading_only: bool,
    #[serde(default)]
    pub where_clause: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SqlMultiTenantConfig {
    pub column: String,
    #[serde(default)]
    pub exclude_tables: Vec<String>,
    #[serde(default)]
    pub require_on_all_tables: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSqlConfig {
    #[serde(default)]
    pub(super) preset: Option<SqlPresetKind>,
    #[serde(default)]
    pub(super) dialect: Option<SqlDialectKind>,
    #[serde(default)]
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) exclude: Vec<String>,
    pub(super) forbid_destructive_ddl: Option<bool>,
    pub(super) forbid_unqualified_dml: Option<bool>,
    pub(super) require_if_not_exists: Option<bool>,
    pub(super) require_primary_key: Option<bool>,
    pub(super) require_explicit_nullability: Option<bool>,
    pub(super) require_table_comment: Option<bool>,
    pub(super) require_column_comment: Option<bool>,
    #[serde(default)]
    pub(super) required_indexes: Vec<SqlRequiredIndex>,
    pub(super) check_foreign_key_integrity: Option<bool>,
    pub(super) require_foreign_key_index: Option<bool>,
    pub(super) forbid_cascade_delete: Option<bool>,
    pub(super) forbid_redundant_indexes: Option<bool>,
    pub(super) forbid_fk_cycles: Option<bool>,
    pub(super) forbid_check_constraints: Option<bool>,
    pub(super) forbid_composite_foreign_keys: Option<bool>,
    #[serde(default)]
    pub(super) forbid_foreign_keys_on: Vec<String>,
    #[serde(default)]
    pub(super) multi_tenant: Option<SqlMultiTenantConfig>,
    pub(super) forbid_modify_existing_migrations: Option<bool>,
    pub(super) forbid_duplicate_migration_versions: Option<bool>,
    pub(super) check_transaction_safety: Option<bool>,
    pub(super) require_concurrent_index: Option<bool>,
    pub(super) require_lock_timeout: Option<bool>,
    pub(super) require_not_valid_constraints: Option<bool>,
    pub(super) forbid_table_rewrite_ddl: Option<bool>,
    pub(super) require_utf8mb4: Option<bool>,
    pub(super) require_strict_tables: Option<bool>,
    pub(super) forbid_float_types: Option<bool>,
    pub(super) require_timestamptz: Option<bool>,
    #[serde(default)]
    pub(super) schema_snapshot: Option<String>,
    pub(super) severity: Option<Severity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SqlConfig {
    #[serde(default)]
    pub preset: Option<SqlPresetKind>,
    #[serde(default)]
    pub dialect: SqlDialectKind,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub forbid_destructive_ddl: bool,
    #[serde(default)]
    pub forbid_unqualified_dml: bool,
    #[serde(default)]
    pub require_if_not_exists: bool,
    #[serde(default)]
    pub require_primary_key: bool,
    #[serde(default)]
    pub require_explicit_nullability: bool,
    #[serde(default)]
    pub require_table_comment: bool,
    #[serde(default)]
    pub require_column_comment: bool,
    #[serde(default)]
    pub required_indexes: Vec<SqlRequiredIndex>,
    // Batch A: relation, index, and multi-tenant integrity
    #[serde(default)]
    pub check_foreign_key_integrity: bool,
    #[serde(default)]
    pub require_foreign_key_index: bool,
    #[serde(default)]
    pub forbid_cascade_delete: bool,
    #[serde(default)]
    pub forbid_redundant_indexes: bool,
    #[serde(default)]
    pub forbid_fk_cycles: bool,
    #[serde(default)]
    pub forbid_check_constraints: bool,
    #[serde(default)]
    pub forbid_composite_foreign_keys: bool,
    #[serde(default)]
    pub forbid_foreign_keys_on: Vec<String>,
    #[serde(default)]
    pub multi_tenant: Option<SqlMultiTenantConfig>,
    // Batch B: migration discipline, dialect online-DDL/type guards, snapshot drift
    #[serde(default)]
    pub forbid_modify_existing_migrations: bool,
    #[serde(default)]
    pub forbid_duplicate_migration_versions: bool,
    #[serde(default)]
    pub check_transaction_safety: bool,
    #[serde(default)]
    pub require_concurrent_index: bool,
    #[serde(default)]
    pub require_lock_timeout: bool,
    #[serde(default)]
    pub require_not_valid_constraints: bool,
    #[serde(default)]
    pub forbid_table_rewrite_ddl: bool,
    #[serde(default)]
    pub require_utf8mb4: bool,
    #[serde(default)]
    pub require_strict_tables: bool,
    #[serde(default)]
    pub forbid_float_types: bool,
    #[serde(default)]
    pub require_timestamptz: bool,
    #[serde(default)]
    pub schema_snapshot: Option<String>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
}

impl Default for SqlConfig {
    fn default() -> Self {
        Self {
            preset: None,
            dialect: SqlDialectKind::Generic,
            paths: Vec::new(),
            exclude: Vec::new(),
            forbid_destructive_ddl: false,
            forbid_unqualified_dml: false,
            require_if_not_exists: false,
            require_primary_key: false,
            require_explicit_nullability: false,
            require_table_comment: false,
            require_column_comment: false,
            required_indexes: Vec::new(),
            check_foreign_key_integrity: false,
            require_foreign_key_index: false,
            forbid_cascade_delete: false,
            forbid_redundant_indexes: false,
            forbid_fk_cycles: false,
            forbid_check_constraints: false,
            forbid_composite_foreign_keys: false,
            forbid_foreign_keys_on: Vec::new(),
            multi_tenant: None,
            forbid_modify_existing_migrations: false,
            forbid_duplicate_migration_versions: false,
            check_transaction_safety: false,
            require_concurrent_index: false,
            require_lock_timeout: false,
            require_not_valid_constraints: false,
            forbid_table_rewrite_ddl: false,
            require_utf8mb4: false,
            require_strict_tables: false,
            forbid_float_types: false,
            require_timestamptz: false,
            schema_snapshot: None,
            severity: Severity::Error,
        }
    }
}

impl SqlConfig {
    pub fn is_active(&self) -> bool {
        !self.paths.is_empty()
    }
}

fn preset_base_sql(dialect: SqlDialectKind, preset: Option<SqlPresetKind>) -> SqlConfig {
    let mut base = SqlConfig {
        preset,
        dialect,
        ..SqlConfig::default()
    };
    let Some(kind) = preset else {
        return base;
    };
    // Tier 1: deterministic static bugs (both `safe` and `recommended`).
    base.check_foreign_key_integrity = true;
    base.check_transaction_safety = true;
    base.forbid_unqualified_dml = true;
    base.forbid_duplicate_migration_versions = true;
    if kind == SqlPresetKind::Safe {
        return base;
    }
    // Tier 2: high-consensus engineering guardrails (`recommended`).
    base.forbid_destructive_ddl = true;
    base.forbid_modify_existing_migrations = true;
    base.require_primary_key = true;
    base.forbid_redundant_indexes = true;
    base.forbid_float_types = true;
    match dialect {
        SqlDialectKind::Postgresql => {
            base.require_concurrent_index = true;
            base.require_lock_timeout = true;
            base.require_not_valid_constraints = true;
            base.forbid_table_rewrite_ddl = true;
            base.require_timestamptz = true;
        }
        SqlDialectKind::Mysql => {
            base.require_utf8mb4 = true;
        }
        SqlDialectKind::Sqlite => {
            base.require_strict_tables = true;
        }
        SqlDialectKind::Generic => {}
    }
    base
}

pub(super) fn resolve_sql(raw: RawSqlConfig) -> Result<SqlConfig, AppError> {
    let dialect = raw.dialect.unwrap_or(SqlDialectKind::Generic);
    let base = preset_base_sql(dialect, raw.preset);
    let cfg = SqlConfig {
        preset: raw.preset,
        dialect,
        paths: raw.paths,
        exclude: raw.exclude,
        forbid_destructive_ddl: raw.forbid_destructive_ddl.unwrap_or(base.forbid_destructive_ddl),
        forbid_unqualified_dml: raw.forbid_unqualified_dml.unwrap_or(base.forbid_unqualified_dml),
        require_if_not_exists: raw.require_if_not_exists.unwrap_or(base.require_if_not_exists),
        require_primary_key: raw.require_primary_key.unwrap_or(base.require_primary_key),
        require_explicit_nullability: raw
            .require_explicit_nullability
            .unwrap_or(base.require_explicit_nullability),
        require_table_comment: raw.require_table_comment.unwrap_or(base.require_table_comment),
        require_column_comment: raw.require_column_comment.unwrap_or(base.require_column_comment),
        required_indexes: raw.required_indexes,
        check_foreign_key_integrity: raw
            .check_foreign_key_integrity
            .unwrap_or(base.check_foreign_key_integrity),
        require_foreign_key_index: raw
            .require_foreign_key_index
            .unwrap_or(base.require_foreign_key_index),
        forbid_cascade_delete: raw.forbid_cascade_delete.unwrap_or(base.forbid_cascade_delete),
        forbid_redundant_indexes: raw
            .forbid_redundant_indexes
            .unwrap_or(base.forbid_redundant_indexes),
        forbid_fk_cycles: raw.forbid_fk_cycles.unwrap_or(base.forbid_fk_cycles),
        forbid_check_constraints: raw
            .forbid_check_constraints
            .unwrap_or(base.forbid_check_constraints),
        forbid_composite_foreign_keys: raw
            .forbid_composite_foreign_keys
            .unwrap_or(base.forbid_composite_foreign_keys),
        forbid_foreign_keys_on: raw.forbid_foreign_keys_on,
        multi_tenant: raw.multi_tenant,
        forbid_modify_existing_migrations: raw
            .forbid_modify_existing_migrations
            .unwrap_or(base.forbid_modify_existing_migrations),
        forbid_duplicate_migration_versions: raw
            .forbid_duplicate_migration_versions
            .unwrap_or(base.forbid_duplicate_migration_versions),
        check_transaction_safety: raw
            .check_transaction_safety
            .unwrap_or(base.check_transaction_safety),
        require_concurrent_index: raw
            .require_concurrent_index
            .unwrap_or(base.require_concurrent_index),
        require_lock_timeout: raw.require_lock_timeout.unwrap_or(base.require_lock_timeout),
        require_not_valid_constraints: raw
            .require_not_valid_constraints
            .unwrap_or(base.require_not_valid_constraints),
        forbid_table_rewrite_ddl: raw
            .forbid_table_rewrite_ddl
            .unwrap_or(base.forbid_table_rewrite_ddl),
        require_utf8mb4: raw.require_utf8mb4.unwrap_or(base.require_utf8mb4),
        require_strict_tables: raw.require_strict_tables.unwrap_or(base.require_strict_tables),
        forbid_float_types: raw.forbid_float_types.unwrap_or(base.forbid_float_types),
        require_timestamptz: raw.require_timestamptz.unwrap_or(base.require_timestamptz),
        schema_snapshot: raw.schema_snapshot,
        severity: raw.severity.unwrap_or(Severity::Error),
    };
    validate_sql(&cfg)?;
    Ok(cfg)
}

pub(super) fn validate_sql(cfg: &SqlConfig) -> Result<(), AppError> {
    validate_globs("sql.paths", &cfg.paths)?;
    validate_globs("sql.exclude", &cfg.exclude)?;
    validate_required_indexes(cfg)?;
    validate_forbid_foreign_keys_on(cfg)?;
    validate_multi_tenant(cfg)?;
    validate_schema_snapshot(cfg)?;
    validate_dialect_rules(cfg)?;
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
        ("require_concurrent_index", cfg.require_concurrent_index),
        ("require_lock_timeout", cfg.require_lock_timeout),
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
