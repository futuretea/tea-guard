use super::ast_util::{canonical_table_name, display_object_name, stmt_start_line};
use super::dialect_types::check_dialect_types_and_charset;
use super::pg_online::check_pg_online_ddl;
use crate::config::{SqlConfig, SqlDialectKind};
use crate::model::{Diagnostic, DiffBaseline, EngineKind};
use globset::GlobSet;
use sqlparser::ast::{
    ContextModifier, Expr, Reset, ResetStatement, Set, SetExpr, Statement, Value,
};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Default)]
pub(super) struct FileMigrationState {
    in_transaction: bool,
    tx_has_ddl: bool,
    tx_has_dml: bool,
    session_lock_timeout: bool,
    local_lock_timeout: Option<bool>,
    tables_created_in_file: HashSet<String>,
}

impl FileMigrationState {
    fn enter_transaction(&mut self) {
        self.in_transaction = true;
        self.tx_has_ddl = false;
        self.tx_has_dml = false;
        self.local_lock_timeout = None;
    }

    fn exit_transaction(&mut self) {
        self.in_transaction = false;
        self.tx_has_ddl = false;
        self.tx_has_dml = false;
        self.local_lock_timeout = None;
    }

    pub(super) fn has_lock_timeout(&self) -> bool {
        self.local_lock_timeout.unwrap_or(self.session_lock_timeout)
    }

    pub(super) fn was_created_in_file(&self, tkey: &str) -> bool {
        self.tables_created_in_file.contains(tkey)
    }
}

pub(super) fn check_migration_file_rules(
    matched_paths: &[String],
    paths: &GlobSet,
    exclude: &GlobSet,
    snapshot_rel: Option<&str>,
    baseline: Option<&DiffBaseline>,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if cfg.forbid_modify_existing_migrations {
        if let Some(b) = baseline {
            check_immutable_migrations(paths, exclude, snapshot_rel, b, cfg, diags);
        }
    }
    if cfg.forbid_duplicate_migration_versions {
        check_duplicate_versions(matched_paths, cfg, diags);
    }
}

fn is_migration_target(
    rel: &str,
    paths: &GlobSet,
    exclude: &GlobSet,
    snapshot_rel: Option<&str>,
) -> bool {
    paths.is_match(rel) && !exclude.is_match(rel) && snapshot_rel != Some(rel)
}

fn check_immutable_migrations(
    paths: &GlobSet,
    exclude: &GlobSet,
    snapshot_rel: Option<&str>,
    baseline: &DiffBaseline,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for rel in &baseline.changed_files {
        if baseline.added_files.contains(rel)
            || !is_migration_target(rel, paths, exclude, snapshot_rel)
        {
            continue;
        }
        diags.push(
            Diagnostic::new(
                "sql/modified-migration",
                EngineKind::Sql,
                cfg.severity,
                rel,
                1,
                format!("Existing migration file '{rel}' was modified after being committed"),
            )
            .with_hint("Append a new forward migration file instead of editing an already committed migration."),
        );
    }
    for rel in &baseline.deleted_files {
        if !is_migration_target(rel, paths, exclude, snapshot_rel) {
            continue;
        }
        diags.push(
            Diagnostic::new(
                "sql/modified-migration",
                EngineKind::Sql,
                cfg.severity,
                rel,
                1,
                format!("Existing migration file '{rel}' was deleted"),
            )
            .with_hint("Keep committed migration history immutable; add a new migration to reverse changes."),
        );
    }
}

fn normalize_version_num(seg: &str) -> String {
    let trimmed = seg.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn extract_migration_version(rel: &str) -> Option<String> {
    let file_name = rel.rsplit('/').next().unwrap_or(rel);
    let stem = file_name.rsplit_once('.').map(|(s, _)| s).unwrap_or(file_name);
    let rest = match stem.as_bytes() {
        [b'V' | b'v', next, ..] if next.is_ascii_digit() => &stem[1..],
        [first, ..] if first.is_ascii_digit() => stem,
        _ => return None,
    };
    let head = rest.split("__").next().unwrap_or(rest);
    parse_numeric_segments(head)
}

fn parse_numeric_segments(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut parts = Vec::new();
    let mut idx = 0;
    while idx < bytes.len() {
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == start {
            return None;
        }
        parts.push(normalize_version_num(&raw[start..idx]));
        if idx == bytes.len() {
            break;
        }
        if !matches!(bytes[idx], b'_' | b'-' | b'.') {
            return None;
        }
        let next_start = idx + 1;
        let next_end = raw[next_start..]
            .find(['_', '-', '.'])
            .map(|off| next_start + off)
            .unwrap_or(bytes.len());
        let next_seg = &raw[next_start..next_end];
        if !next_seg.is_empty() && next_seg.bytes().all(|b| b.is_ascii_digit()) {
            idx = next_start;
        } else {
            break;
        }
    }
    (!parts.is_empty()).then(|| parts.join("."))
}

fn check_duplicate_versions(
    matched_paths: &[String],
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let mut seen: BTreeMap<(String, String), String> = BTreeMap::new();
    for rel in matched_paths {
        let Some(ver) = extract_migration_version(rel) else {
            continue;
        };
        let parent = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
        let key = (parent, ver.clone());
        if let Some(prev) = seen.get(&key) {
            diags.push(
                Diagnostic::new(
                    "sql/duplicate-migration-version",
                    EngineKind::Sql,
                    cfg.severity,
                    rel,
                    1,
                    format!(
                        "Duplicate migration version '{ver}' in '{rel}' conflicts with '{prev}'"
                    ),
                )
                .with_hint("Assign a unique monotonically increasing version prefix to each migration."),
            );
        } else {
            seen.insert(key, rel.clone());
        }
    }
}

pub(super) fn check_migration_statement(
    file: &str,
    stmt: &Statement,
    state: &mut FileMigrationState,
    cfg: &SqlConfig,
    emit_diags: bool,
    diags: &mut Vec<Diagnostic>,
) {
    if handle_tx_control(file, stmt, state, cfg, emit_diags, diags) {
        return;
    }
    apply_session_settings(stmt, state);

    let line = stmt_start_line(stmt);
    if emit_diags {
        check_tx_and_online_ddl(file, line, stmt, state, cfg, diags);
        check_dialect_types_and_charset(file, line, stmt, cfg, diags);
    }

    if let Statement::CreateTable(ct) = stmt {
        if !ct.temporary && ct.partition_of.is_none() {
            let key = canonical_table_name(&ct.name);
            if !key.is_empty() {
                state.tables_created_in_file.insert(key);
            }
        }
    }
}

fn handle_tx_control(
    file: &str,
    stmt: &Statement,
    state: &mut FileMigrationState,
    cfg: &SqlConfig,
    emit_diags: bool,
    diags: &mut Vec<Diagnostic>,
) -> bool {
    match stmt {
        Statement::StartTransaction { statements, .. } => {
            if statements.is_empty() {
                state.enter_transaction();
            } else {
                let prev = state.in_transaction;
                state.enter_transaction();
                for inner in statements {
                    check_migration_statement(file, inner, state, cfg, emit_diags, diags);
                }
                if !prev {
                    state.exit_transaction();
                }
            }
            true
        }
        Statement::Commit { chain, .. } => {
            end_or_chain_tx(state, *chain);
            true
        }
        Statement::Rollback { chain, savepoint } => {
            if savepoint.is_none() {
                end_or_chain_tx(state, *chain);
            }
            true
        }
        _ => false,
    }
}

fn end_or_chain_tx(state: &mut FileMigrationState, chain: bool) {
    if chain {
        state.enter_transaction();
    } else {
        state.exit_transaction();
    }
}

fn apply_session_settings(stmt: &Statement, state: &mut FileMigrationState) {
    match stmt {
        Statement::Set(set_stmt) => update_lock_timeout_state(set_stmt, state),
        Statement::Reset(reset_stmt) => apply_reset_lock_timeout(reset_stmt, state),
        _ => {}
    }
}

fn update_lock_timeout_state(set_stmt: &Set, state: &mut FileMigrationState) {
    let Set::SingleAssignment {
        scope,
        variable,
        values,
        ..
    } = set_stmt
    else {
        return;
    };
    if canonical_table_name(variable) != "lock_timeout" {
        return;
    }
    let active = values.first().is_some_and(is_nonzero_timeout_expr);
    if matches!(scope, Some(ContextModifier::Local)) {
        if state.in_transaction {
            state.local_lock_timeout = Some(active);
        }
    } else {
        state.session_lock_timeout = active;
        state.local_lock_timeout = None;
    }
}

fn apply_reset_lock_timeout(reset_stmt: &ResetStatement, state: &mut FileMigrationState) {
    let resets_lock = match &reset_stmt.reset {
        Reset::ALL => true,
        Reset::ConfigurationParameter(name) => canonical_table_name(name) == "lock_timeout",
        Reset::SessionAuthorization => false,
    };
    if resets_lock {
        state.session_lock_timeout = false;
        state.local_lock_timeout = None;
    }
}

fn is_nonzero_timeout_expr(expr: &Expr) -> bool {
    let raw = match expr {
        Expr::Value(v) => match &v.value {
            Value::SingleQuotedString(s) | Value::DoubleQuotedString(s) => s.as_str(),
            Value::Number(n, _) => n.as_str(),
            _ => return false,
        },
        Expr::Identifier(id) => id.value.as_str(),
        _ => return false,
    };
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "default" {
        return false;
    }
    let digits: String = lower
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    digits.parse::<f64>().is_ok_and(|v| v > 0.0)
}

fn check_tx_and_online_ddl(
    file: &str,
    line: usize,
    stmt: &Statement,
    state: &mut FileMigrationState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if cfg.check_transaction_safety {
        check_transaction_safety(file, line, stmt, state, cfg, diags);
    }
    if cfg.dialect == SqlDialectKind::Postgresql {
        check_pg_online_ddl(file, line, stmt, state, cfg, diags);
    }
}

fn is_non_temp_ddl(stmt: &Statement) -> bool {
    match stmt {
        Statement::CreateTable(ct) => !ct.temporary,
        Statement::CreateIndex(_) | Statement::AlterTable(_) | Statement::Truncate(_) => true,
        Statement::Drop { temporary, .. } => !temporary,
        _ => false,
    }
}

fn is_dml_stmt(stmt: &Statement) -> bool {
    match stmt {
        Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_) => true,
        Statement::Query(q) => matches!(
            q.body.as_ref(),
            SetExpr::Delete(_) | SetExpr::Update(_) | SetExpr::Insert(_)
        ),
        _ => false,
    }
}

fn check_transaction_safety(
    file: &str,
    line: usize,
    stmt: &Statement,
    state: &mut FileMigrationState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if !state.in_transaction {
        return;
    }
    if cfg.dialect == SqlDialectKind::Postgresql {
        if let Statement::CreateIndex(ci) = stmt {
            if ci.concurrently {
                diags.push(
                    Diagnostic::new(
                        "sql/concurrent-in-transaction",
                        EngineKind::Sql,
                        cfg.severity,
                        file,
                        line,
                        format!(
                            "`CREATE INDEX CONCURRENTLY` on '{}' cannot run inside a transaction block",
                            display_object_name(&ci.table_name)
                        ),
                    )
                    .with_hint("Move `CREATE INDEX CONCURRENTLY` outside `BEGIN ... COMMIT`."),
                );
            }
        }
    } else if cfg.dialect == SqlDialectKind::Mysql {
        let ddl = is_non_temp_ddl(stmt);
        let dml = is_dml_stmt(stmt);
        if ddl {
            state.tx_has_ddl = true;
        }
        if dml {
            state.tx_has_dml = true;
        }
        if (ddl || dml) && state.tx_has_ddl && state.tx_has_dml {
            diags.push(
                Diagnostic::new(
                    "sql/ddl-dml-mixed-transaction",
                    EngineKind::Sql,
                    cfg.severity,
                    file,
                    line,
                    "Mixing non-temporary DDL and DML inside a MySQL transaction breaks atomic rollback",
                )
                .with_hint("MySQL implicitly commits on DDL; split DDL and DML into separate migration steps."),
            );
        }
    }
}
