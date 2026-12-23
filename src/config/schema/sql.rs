use super::default_error_severity;
use crate::model::Severity;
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
pub(crate) struct RawSqlConfig {
    #[serde(default)]
    pub(crate) preset: Option<SqlPresetKind>,
    #[serde(default)]
    pub(crate) dialect: Option<SqlDialectKind>,
    #[serde(default)]
    pub(crate) paths: Vec<String>,
    #[serde(default)]
    pub(crate) exclude: Vec<String>,
    #[serde(default)]
    pub(crate) min_version: Option<String>,
    pub(crate) implicit_transaction: Option<bool>,
    pub(crate) forbid_destructive_ddl: Option<bool>,
    pub(crate) forbid_unqualified_dml: Option<bool>,
    pub(crate) require_if_not_exists: Option<bool>,
    pub(crate) require_primary_key: Option<bool>,
    pub(crate) require_explicit_nullability: Option<bool>,
    pub(crate) require_table_comment: Option<bool>,
    pub(crate) require_column_comment: Option<bool>,
    #[serde(default)]
    pub(crate) required_indexes: Vec<SqlRequiredIndex>,
    pub(crate) check_foreign_key_integrity: Option<bool>,
    pub(crate) require_foreign_key_index: Option<bool>,
    pub(crate) forbid_cascade_delete: Option<bool>,
    pub(crate) forbid_cascade_update: Option<bool>,
    pub(crate) forbid_redundant_indexes: Option<bool>,
    pub(crate) forbid_fk_cycles: Option<bool>,
    pub(crate) forbid_check_constraints: Option<bool>,
    pub(crate) forbid_composite_foreign_keys: Option<bool>,
    #[serde(default)]
    pub(crate) forbid_foreign_keys_on: Vec<String>,
    #[serde(default)]
    pub(crate) multi_tenant: Option<SqlMultiTenantConfig>,
    pub(crate) forbid_modify_existing_migrations: Option<bool>,
    pub(crate) forbid_duplicate_migration_versions: Option<bool>,
    pub(crate) require_down_migration: Option<bool>,
    pub(crate) check_transaction_safety: Option<bool>,
    pub(crate) require_concurrent_index: Option<bool>,
    pub(crate) require_concurrent_drop_index: Option<bool>,
    pub(crate) require_single_statement_concurrent_index: Option<bool>,
    pub(crate) require_lock_timeout: Option<bool>,
    pub(crate) require_statement_timeout: Option<bool>,
    #[serde(default)]
    pub(crate) max_altered_tables_per_migration: Option<usize>,
    pub(crate) require_not_valid_constraints: Option<bool>,
    pub(crate) forbid_table_rewrite_ddl: Option<bool>,
    pub(crate) require_utf8mb4: Option<bool>,
    pub(crate) require_strict_tables: Option<bool>,
    pub(crate) forbid_float_types: Option<bool>,
    pub(crate) require_timestamptz: Option<bool>,
    #[serde(default)]
    pub(crate) schema_snapshot: Option<String>,
    pub(crate) severity: Option<Severity>,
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
    pub min_version: Option<String>,
    #[serde(default)]
    pub implicit_transaction: bool,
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
    #[serde(default)]
    pub check_foreign_key_integrity: bool,
    #[serde(default)]
    pub require_foreign_key_index: bool,
    #[serde(default)]
    pub forbid_cascade_delete: bool,
    #[serde(default)]
    pub forbid_cascade_update: bool,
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
    #[serde(default)]
    pub forbid_modify_existing_migrations: bool,
    #[serde(default)]
    pub forbid_duplicate_migration_versions: bool,
    #[serde(default)]
    pub require_down_migration: bool,
    #[serde(default)]
    pub check_transaction_safety: bool,
    #[serde(default)]
    pub require_concurrent_index: bool,
    #[serde(default)]
    pub require_concurrent_drop_index: bool,
    #[serde(default)]
    pub require_single_statement_concurrent_index: bool,
    #[serde(default)]
    pub require_lock_timeout: bool,
    #[serde(default)]
    pub require_statement_timeout: bool,
    #[serde(default)]
    pub max_altered_tables_per_migration: Option<usize>,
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
            min_version: None,
            implicit_transaction: false,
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
            forbid_cascade_update: false,
            forbid_redundant_indexes: false,
            forbid_fk_cycles: false,
            forbid_check_constraints: false,
            forbid_composite_foreign_keys: false,
            forbid_foreign_keys_on: Vec::new(),
            multi_tenant: None,
            forbid_modify_existing_migrations: false,
            forbid_duplicate_migration_versions: false,
            require_down_migration: false,
            check_transaction_safety: false,
            require_concurrent_index: false,
            require_concurrent_drop_index: false,
            require_single_statement_concurrent_index: false,
            require_lock_timeout: false,
            require_statement_timeout: false,
            max_altered_tables_per_migration: None,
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

pub(crate) fn resolve_sql(raw: RawSqlConfig) -> SqlConfig {
    let dialect = raw.dialect.unwrap_or(SqlDialectKind::Generic);
    let base = preset_base_sql(dialect, raw.preset);
    SqlConfig {
        preset: raw.preset,
        dialect,
        paths: raw.paths,
        exclude: raw.exclude,
        min_version: raw.min_version,
        implicit_transaction: raw.implicit_transaction.unwrap_or(base.implicit_transaction),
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
        forbid_cascade_update: raw.forbid_cascade_update.unwrap_or(base.forbid_cascade_update),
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
        require_down_migration: raw.require_down_migration.unwrap_or(base.require_down_migration),
        check_transaction_safety: raw
            .check_transaction_safety
            .unwrap_or(base.check_transaction_safety),
        require_concurrent_index: raw
            .require_concurrent_index
            .unwrap_or(base.require_concurrent_index),
        require_concurrent_drop_index: raw
            .require_concurrent_drop_index
            .unwrap_or(base.require_concurrent_drop_index),
        require_single_statement_concurrent_index: raw
            .require_single_statement_concurrent_index
            .unwrap_or(base.require_single_statement_concurrent_index),
        require_lock_timeout: raw.require_lock_timeout.unwrap_or(base.require_lock_timeout),
        require_statement_timeout: raw
            .require_statement_timeout
            .unwrap_or(base.require_statement_timeout),
        max_altered_tables_per_migration: raw
            .max_altered_tables_per_migration
            .or(base.max_altered_tables_per_migration),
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
    }
}

/// Parse a SQL migration version string (e.g. `"114"`, `"v001_02"`, `"2026.01.15"`) into
/// numeric segments for deterministic, non-lexicographic version ordering (`"99" < "114"`).
pub fn parse_sql_version_segments(raw: &str) -> Option<Vec<u128>> {
    let trimmed = raw.trim();
    let rest = match trimmed.as_bytes() {
        [b'V' | b'v', next, ..] if next.is_ascii_digit() => &trimmed[1..],
        [first, ..] if first.is_ascii_digit() => trimmed,
        _ => return None,
    };
    let mut parts = Vec::new();
    for seg in rest.split(['_', '-', '.']) {
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parts.push(seg.parse::<u128>().ok()?);
    }
    (!parts.is_empty()).then_some(parts)
}
