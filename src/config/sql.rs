use super::types::default_error_severity;
use super::validate::validate_globs;
use crate::model::{AppError, Severity};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SqlDialectKind {
    #[default]
    Generic,
    Postgresql,
    Mysql,
    Sqlite,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SqlConfig {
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
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
}

impl Default for SqlConfig {
    fn default() -> Self {
        Self {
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
            severity: Severity::Error,
        }
    }
}

impl SqlConfig {
    pub fn is_active(&self) -> bool {
        !self.paths.is_empty()
    }
}

pub(super) fn validate_sql(cfg: &SqlConfig) -> Result<(), AppError> {
    validate_globs("sql.paths", &cfg.paths)?;
    validate_globs("sql.exclude", &cfg.exclude)?;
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
    }
    Ok(())
}
