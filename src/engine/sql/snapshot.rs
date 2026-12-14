use super::ast_util::parse_sql;
use super::catalog::{ForeignKeyState, IndexColOrder, SchemaCatalog, TableState};
use crate::config::SqlConfig;
use crate::model::{normalize_rel_path, Diagnostic, EngineKind, FileSnapshot};
use sqlparser::ast::ReferentialAction;
use std::collections::BTreeSet;

pub(super) fn check_schema_snapshot(
    cfg: &SqlConfig,
    files: &[FileSnapshot],
    migrations_catalog: &SchemaCatalog,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(raw_path) = &cfg.schema_snapshot else {
        return;
    };
    let snap_path = normalize_rel_path(raw_path.trim());
    let Some(snap_file) = files
        .iter()
        .find(|f| normalize_rel_path(&f.rel_path) == snap_path)
    else {
        diags.push(
            Diagnostic::new(
                "sql/schema-drift",
                EngineKind::Sql,
                cfg.severity,
                config_file,
                0,
                format!("Configured `sql.schema_snapshot` file '{snap_path}' was not found in repository"),
            )
            .with_hint("Commit the schema snapshot file or update `sql.schema_snapshot`."),
        );
        return;
    };

    let stmts = match parse_sql(cfg.dialect, &snap_file.content) {
        Ok(s) => s,
        Err(err) => {
            diags.push(
                Diagnostic::new(
                    "sql/parse-error",
                    EngineKind::Sql,
                    cfg.severity,
                    &snap_path,
                    1,
                    format!("Failed to parse schema snapshot ({:?}): {err}", cfg.dialect),
                )
                .with_hint("Check schema snapshot SQL syntax or `sql.dialect`."),
            );
            return;
        }
    };

    let mut snap_catalog = SchemaCatalog::default();
    for stmt in &stmts {
        snap_catalog.apply_statement(&snap_path, stmt);
    }

    diff_catalogs(migrations_catalog, &snap_catalog, &snap_path, cfg, diags);
}

fn diff_catalogs(
    mig: &SchemaCatalog,
    snap: &SchemaCatalog,
    snap_path: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for (tkey, mig_tbl) in &mig.tables {
        let Some(snap_tbl) = snap.tables.get(tkey) else {
            diags.push(drift_diag(
                cfg,
                snap_path,
                1,
                format!("Table '{}' exists in migrations but is missing from schema snapshot", mig_tbl.display_name),
            ));
            continue;
        };
        diff_table(mig, snap, mig_tbl, snap_tbl, snap_path, cfg, diags);
    }
    for (tkey, snap_tbl) in &snap.tables {
        if !mig.tables.contains_key(tkey) {
            diags.push(drift_diag(
                cfg,
                snap_path,
                snap_tbl.defined_line,
                format!("Table '{}' exists in schema snapshot but not in replayed migrations", snap_tbl.display_name),
            ));
        }
    }
}

fn diff_table(
    mig_cat: &SchemaCatalog,
    snap_cat: &SchemaCatalog,
    mig_tbl: &TableState,
    snap_tbl: &TableState,
    snap_path: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if mig_tbl.is_strict != snap_tbl.is_strict {
        diags.push(drift_diag(
            cfg,
            snap_path,
            snap_tbl.defined_line,
            format!(
                "Table '{}' STRICT option drift: migrations STRICT={}, snapshot STRICT={}",
                mig_tbl.display_name, mig_tbl.is_strict, snap_tbl.is_strict
            ),
        ));
    }
    diff_columns(mig_tbl, snap_tbl, snap_path, cfg, diags);
    diff_primary_key(mig_tbl, snap_tbl, snap_path, cfg, diags);
    diff_indexes(mig_tbl, snap_tbl, snap_path, cfg, diags);
    diff_foreign_keys(mig_cat, snap_cat, mig_tbl, snap_tbl, snap_path, cfg, diags);
}

fn diff_columns(
    mig_tbl: &TableState,
    snap_tbl: &TableState,
    snap_path: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for (ckey, mcol) in &mig_tbl.columns {
        let Some(scol) = snap_tbl.columns.get(ckey) else {
            diags.push(drift_diag(
                cfg,
                snap_path,
                snap_tbl.defined_line,
                format!(
                    "Column '{}.{}' exists in migrations but is missing from schema snapshot",
                    mig_tbl.display_name, mcol.display_name
                ),
            ));
            continue;
        };
        if mcol.data_type_norm != scol.data_type_norm {
            diags.push(drift_diag(
                cfg,
                snap_path,
                scol.defined_line,
                format!(
                    "Column '{}.{}' type drift: migrations define '{}', snapshot defines '{}'",
                    mig_tbl.display_name, mcol.display_name, mcol.data_type_norm, scol.data_type_norm
                ),
            ));
        }
        let mig_null = mcol.is_nullable.unwrap_or(true);
        let snap_null = scol.is_nullable.unwrap_or(true);
        if mig_null != snap_null {
            let m_lbl = if mig_null { "NULL" } else { "NOT NULL" };
            let s_lbl = if snap_null { "NULL" } else { "NOT NULL" };
            diags.push(drift_diag(
                cfg,
                snap_path,
                scol.defined_line,
                format!(
                    "Column '{}.{}' nullability drift: migrations define `{m_lbl}`, snapshot defines `{s_lbl}`",
                    mig_tbl.display_name, mcol.display_name
                ),
            ));
        }
    }
    for (ckey, scol) in &snap_tbl.columns {
        if !mig_tbl.columns.contains_key(ckey) {
            diags.push(drift_diag(
                cfg,
                snap_path,
                scol.defined_line,
                format!(
                    "Column '{}.{}' exists in schema snapshot but not in replayed migrations",
                    snap_tbl.display_name, scol.display_name
                ),
            ));
        }
    }
}

fn pk_columns(table: &TableState) -> Vec<String> {
    table
        .indexes
        .iter()
        .find(|i| i.from_primary_key)
        .map(|i| i.columns.clone())
        .unwrap_or_default()
}

fn diff_primary_key(
    mig_tbl: &TableState,
    snap_tbl: &TableState,
    snap_path: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let mpk = pk_columns(mig_tbl);
    let spk = pk_columns(snap_tbl);
    if mpk != spk {
        diags.push(drift_diag(
            cfg,
            snap_path,
            snap_tbl.defined_line,
            format!(
                "Table '{}' PRIMARY KEY drift: migrations define ({}), snapshot defines ({})",
                mig_tbl.display_name,
                mpk.join(", "),
                spk.join(", ")
            ),
        ));
    }
}

type IndexSig = (
    bool,
    Vec<(String, IndexColOrder)>,
    Vec<String>,
    Option<String>,
    Option<String>,
);

fn index_sigs(table: &TableState) -> BTreeSet<IndexSig> {
    table
        .indexes
        .iter()
        .filter(|i| !i.from_primary_key)
        .map(|i| {
            let cols = i
                .columns
                .iter()
                .cloned()
                .zip(i.col_orders.iter().copied())
                .collect();
            (
                i.unique,
                cols,
                i.include.clone(),
                i.method.clone(),
                i.predicate_norm.clone(),
            )
        })
        .collect()
}

fn format_ordered_col((col, ord): &(String, IndexColOrder)) -> String {
    let mut s = col.clone();
    if ord.desc {
        s.push_str(" DESC");
    }
    match ord.nulls_first {
        Some(true) => s.push_str(" NULLS FIRST"),
        Some(false) => s.push_str(" NULLS LAST"),
        None => {}
    }
    s
}

fn format_idx_sig((unique, cols, include, method, pred): &IndexSig) -> String {
    let kind = if *unique { "UNIQUE INDEX" } else { "INDEX" };
    let using_part = method
        .as_deref()
        .map(|m| format!(" USING {m}"))
        .unwrap_or_default();
    let col_list: Vec<String> = cols.iter().map(format_ordered_col).collect();
    let inc_part = if include.is_empty() {
        String::new()
    } else {
        format!(" INCLUDE ({})", include.join(", "))
    };
    let where_part = pred
        .as_deref()
        .map(|p| format!(" WHERE {p}"))
        .unwrap_or_default();
    format!("{kind}{using_part} ({}){inc_part}{where_part}", col_list.join(", "))
}

fn diff_indexes(
    mig_tbl: &TableState,
    snap_tbl: &TableState,
    snap_path: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let m_set = index_sigs(mig_tbl);
    let s_set = index_sigs(snap_tbl);
    for sig in m_set.difference(&s_set) {
        diags.push(drift_diag(
            cfg,
            snap_path,
            snap_tbl.defined_line,
            format!(
                "Table '{}' is missing {} in schema snapshot",
                mig_tbl.display_name,
                format_idx_sig(sig)
            ),
        ));
    }
    for sig in s_set.difference(&m_set) {
        diags.push(drift_diag(
            cfg,
            snap_path,
            snap_tbl.defined_line,
            format!(
                "Table '{}' has extra {} in schema snapshot not present in migrations",
                snap_tbl.display_name,
                format_idx_sig(sig)
            ),
        ));
    }
}

type FkSig = (Vec<String>, String, Vec<String>, Option<String>);

fn resolve_fk_sig(cat: &SchemaCatalog, fk: &ForeignKeyState) -> FkSig {
    let ref_cols = if fk.ref_columns.is_empty() {
        cat.tables
            .get(&fk.ref_table)
            .map(pk_columns)
            .unwrap_or_default()
    } else {
        fk.ref_columns.clone()
    };
    let on_del = match fk.on_delete {
        None | Some(ReferentialAction::NoAction) => None,
        Some(action) => Some(action_label(action)),
    };
    (fk.columns.clone(), fk.ref_table.clone(), ref_cols, on_del)
}

fn action_label(action: ReferentialAction) -> String {
    action.to_string().to_ascii_lowercase()
}

fn format_fk_sig((cols, rt, rcols, on_del): &FkSig) -> String {
    let suffix = match on_del {
        Some(act) => format!(" ON DELETE {}", act.to_ascii_uppercase()),
        None => String::new(),
    };
    format!("({}) -> {}({}){suffix}", cols.join(", "), rt, rcols.join(", "))
}

fn diff_foreign_keys(
    mig_cat: &SchemaCatalog,
    snap_cat: &SchemaCatalog,
    mig_tbl: &TableState,
    snap_tbl: &TableState,
    snap_path: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let m_set: BTreeSet<FkSig> = mig_tbl
        .foreign_keys
        .iter()
        .map(|fk| resolve_fk_sig(mig_cat, fk))
        .collect();
    let s_set: BTreeSet<FkSig> = snap_tbl
        .foreign_keys
        .iter()
        .map(|fk| resolve_fk_sig(snap_cat, fk))
        .collect();
    for sig in m_set.difference(&s_set) {
        diags.push(drift_diag(
            cfg,
            snap_path,
            snap_tbl.defined_line,
            format!(
                "Table '{}' is missing foreign key {} in schema snapshot",
                mig_tbl.display_name,
                format_fk_sig(sig)
            ),
        ));
    }
    for sig in s_set.difference(&m_set) {
        diags.push(drift_diag(
            cfg,
            snap_path,
            snap_tbl.defined_line,
            format!(
                "Table '{}' has extra foreign key {} in schema snapshot",
                snap_tbl.display_name,
                format_fk_sig(sig)
            ),
        ));
    }
}

fn drift_diag(cfg: &SqlConfig, snap_path: &str, line: usize, message: String) -> Diagnostic {
    Diagnostic::new("sql/schema-drift", EngineKind::Sql, cfg.severity, snap_path, line, message)
        .with_hint("Regenerate the committed schema snapshot from migrations so both match.")
}
