use super::ast_util::{canonical_table_str, clean_ident_str};
use super::catalog::{ForeignKeyState, IndexColOrder, IndexState, SchemaCatalog, TableState};
use crate::config::{SqlConfig, SqlMultiTenantConfig};
use crate::model::{Diagnostic, EngineKind};
use sqlparser::ast::ReferentialAction;
use std::collections::HashSet;

pub(super) fn check_integrity_rules(
    catalog: &SchemaCatalog,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for table in catalog.tables.values() {
        if cfg.check_foreign_key_integrity {
            check_table_fk_integrity(catalog, table, cfg, diags);
        }
        if cfg.require_foreign_key_index {
            check_table_fk_indexes(table, cfg, diags);
        }
        if cfg.forbid_cascade_delete {
            check_table_cascade_delete(table, cfg, diags);
        }
        if cfg.forbid_redundant_indexes {
            check_table_redundant_indexes(table, cfg, diags);
        }
    }
    if let Some(mt) = &cfg.multi_tenant {
        check_multi_tenant(catalog, mt, cfg, diags);
    }
}

fn sorted_cols(cols: &[String]) -> Vec<String> {
    let mut v = cols.to_vec();
    v.sort();
    v
}

fn check_table_fk_integrity(
    catalog: &SchemaCatalog,
    table: &TableState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for fk in &table.foreign_keys {
        if fk.on_delete == Some(ReferentialAction::SetNull) {
            check_fk_set_null(table, fk, cfg, diags);
        }
        check_fk_target(catalog, table, fk, cfg, diags);
    }
}

fn check_fk_set_null(
    table: &TableState,
    fk: &ForeignKeyState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for col_key in &fk.columns {
        let Some(col) = table.columns.get(col_key) else {
            continue;
        };
        if col.is_nullable == Some(false) {
            diags.push(
                Diagnostic::new(
                    "sql/invalid-fk-set-null",
                    EngineKind::Sql,
                    cfg.severity,
                    &fk.defined_file,
                    fk.defined_line,
                    format!(
                        "Foreign key on '{}.{}' uses `ON DELETE SET NULL`, but column '{}' is `NOT NULL`",
                        table.display_name,
                        fk.columns.join(", "),
                        col.display_name
                    ),
                )
                .with_hint("Make the referencing column nullable (`NULL`) or change `ON DELETE` to `RESTRICT`/`NO ACTION`."),
            );
        }
    }
}

fn check_fk_target(
    catalog: &SchemaCatalog,
    table: &TableState,
    fk: &ForeignKeyState,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(parent) = catalog.tables.get(&fk.ref_table) else {
        return;
    };
    if fk.ref_columns.is_empty() {
        let has_matching_pk = parent
            .indexes
            .iter()
            .any(|idx| idx.from_primary_key && !idx.is_partial && idx.columns.len() == fk.columns.len());
        if !has_matching_pk {
            diags.push(
                Diagnostic::new(
                    "sql/invalid-fk-target",
                    EngineKind::Sql,
                    cfg.severity,
                    &fk.defined_file,
                    fk.defined_line,
                    format!(
                        "Foreign key on '{}({})' implicitly references '{}', which has no matching PRIMARY KEY",
                        table.display_name,
                        fk.columns.join(", "),
                        fk.ref_table_display
                    ),
                )
                .with_hint("Define a matching PRIMARY KEY on the parent table or specify referenced UNIQUE columns explicitly."),
            );
        }
        return;
    }

    let cols_exist = fk.ref_columns.len() == fk.columns.len()
        && fk.ref_columns.iter().all(|c| parent.columns.contains_key(c));
    let want = sorted_cols(&fk.ref_columns);
    let has_unique_target = cols_exist
        && parent
            .indexes
            .iter()
            .any(|idx| idx.unique && !idx.is_partial && sorted_cols(&idx.columns) == want);

    if !has_unique_target {
        diags.push(
            Diagnostic::new(
                "sql/invalid-fk-target",
                EngineKind::Sql,
                cfg.severity,
                &fk.defined_file,
                fk.defined_line,
                format!(
                    "Foreign key on '{}({})' references '{}({})', which is not covered by a non-partial PRIMARY KEY or UNIQUE constraint",
                    table.display_name,
                    fk.columns.join(", "),
                    parent.display_name,
                    fk.ref_columns.join(", ")
                ),
            )
            .with_hint("Ensure the referenced columns exist and have a full-table PRIMARY KEY or UNIQUE constraint."),
        );
    }
}

fn check_table_fk_indexes(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for fk in &table.foreign_keys {
        let want = sorted_cols(&fk.columns);
        let covered = table.indexes.iter().any(|idx| {
            !idx.is_partial
                && idx.columns.len() >= want.len()
                && sorted_cols(&idx.columns[..want.len()]) == want
        });
        if !covered {
            diags.push(
                Diagnostic::new(
                    "sql/missing-fk-index",
                    EngineKind::Sql,
                    cfg.severity,
                    &fk.defined_file,
                    fk.defined_line,
                    format!(
                        "Foreign key '{}({})' -> '{}' has no covering leading index on child table",
                        table.display_name,
                        fk.columns.join(", "),
                        fk.ref_table_display
                    ),
                )
                .with_hint(format!(
                    "Add an index on '{}({})' to prevent full child-table scans on parent deletes and joins.",
                    table.display_name,
                    fk.columns.join(", ")
                )),
            );
        }
    }
}

fn check_table_cascade_delete(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for fk in &table.foreign_keys {
        if fk.on_delete == Some(ReferentialAction::Cascade) {
            diags.push(
                Diagnostic::new(
                    "sql/cascade-delete",
                    EngineKind::Sql,
                    cfg.severity,
                    &fk.defined_file,
                    fk.defined_line,
                    format!(
                        "Foreign key '{}({})' -> '{}' uses `ON DELETE CASCADE`",
                        table.display_name,
                        fk.columns.join(", "),
                        fk.ref_table_display
                    ),
                )
                .with_hint("Prefer `ON DELETE RESTRICT` or `NO ACTION` and orchestrate deletions explicitly."),
            );
        }
    }
}

fn nulls_are_opposite(a: Option<bool>, b: Option<bool>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x != y,
        _ => false,
    }
}

fn orders_compatible(a: &[IndexColOrder], b_prefix: &[IndexColOrder]) -> bool {
    if a.len() != b_prefix.len() {
        return false;
    }
    if a == b_prefix {
        return true;
    }
    a.iter()
        .zip(b_prefix.iter())
        .all(|(oa, ob)| oa.desc != ob.desc && nulls_are_opposite(oa.nulls_first, ob.nulls_first))
}

fn is_prefix_covered(idx_a: &IndexState, idx_b: &IndexState) -> bool {
    if idx_a.predicate_norm != idx_b.predicate_norm || idx_a.method != idx_b.method {
        return false;
    }
    if idx_b.columns.len() < idx_a.columns.len() || !idx_b.columns.starts_with(&idx_a.columns) {
        return false;
    }
    if !orders_compatible(&idx_a.col_orders, &idx_b.col_orders[..idx_a.columns.len()]) {
        return false;
    }
    idx_a
        .include
        .iter()
        .all(|c| idx_b.columns.contains(c) || idx_b.include.contains(c))
}

fn is_redundant_against(
    idx_a: &IndexState,
    pos_a: usize,
    idx_b: &IndexState,
    pos_b: usize,
) -> bool {
    if !is_prefix_covered(idx_a, idx_b) {
        return false;
    }
    let same_len = idx_b.columns.len() == idx_a.columns.len();
    if !idx_a.unique {
        return !same_len || idx_b.unique || pos_b < pos_a;
    }
    same_len
        && idx_b.unique
        && (idx_b.from_primary_key || (!idx_a.from_primary_key && pos_b < pos_a))
}

fn index_label(idx: &IndexState) -> String {
    let prefix = if idx.from_primary_key {
        "PRIMARY KEY"
    } else if idx.unique {
        "UNIQUE index"
    } else {
        "index"
    };
    match &idx.name {
        Some(n) => format!("{prefix} '{n}' ({})", idx.columns.join(", ")),
        None => format!("{prefix} ({})", idx.columns.join(", ")),
    }
}

fn check_table_redundant_indexes(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for (i, idx_a) in table.indexes.iter().enumerate() {
        if idx_a.from_primary_key {
            continue;
        }
        let covering = table
            .indexes
            .iter()
            .enumerate()
            .find(|&(j, idx_b)| i != j && is_redundant_against(idx_a, i, idx_b, j));
        if let Some((_, idx_b)) = covering {
            diags.push(
                Diagnostic::new(
                    "sql/redundant-index",
                    EngineKind::Sql,
                    cfg.severity,
                    &idx_a.defined_file,
                    idx_a.defined_line,
                    format!(
                        "Redundant {} on '{}' is already covered by {}",
                        index_label(idx_a),
                        table.display_name,
                        index_label(idx_b)
                    ),
                )
                .with_hint("Drop the redundant index to save write amplification and storage."),
            );
        }
    }
}

fn check_multi_tenant(
    catalog: &SchemaCatalog,
    mt: &SqlMultiTenantConfig,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let tenant_col = clean_ident_str(&mt.column);
    let excluded: HashSet<String> = mt
        .exclude_tables
        .iter()
        .map(|t| canonical_table_str(t))
        .collect();

    for (tkey, table) in &catalog.tables {
        if excluded.contains(tkey) {
            continue;
        }
        let has_tenant_col = table.columns.contains_key(&tenant_col);
        if mt.require_on_all_tables && !has_tenant_col {
            diags.push(
                Diagnostic::new(
                    "sql/missing-tenant-column",
                    EngineKind::Sql,
                    cfg.severity,
                    &table.defined_file,
                    table.defined_line,
                    format!(
                        "Table '{}' is missing required multi-tenant column '{}'",
                        table.display_name, mt.column
                    ),
                )
                .with_hint(format!(
                    "Add '{}' to '{}' or list the table under `sql.multi_tenant.exclude_tables`.",
                    mt.column, table.display_name
                )),
            );
        }
        if !has_tenant_col && !mt.require_on_all_tables {
            continue;
        }
        for idx in &table.indexes {
            if idx.unique && !idx.from_primary_key && !idx.columns.contains(&tenant_col) {
                diags.push(
                    Diagnostic::new(
                        "sql/tenant-unscoped-unique",
                        EngineKind::Sql,
                        cfg.severity,
                        &idx.defined_file,
                        idx.defined_line,
                        format!(
                            "Unique index ({}) on multi-tenant table '{}' does not include tenant column '{}'",
                            idx.columns.join(", "),
                            table.display_name,
                            mt.column
                        ),
                    )
                    .with_hint(format!(
                        "Include '{}' in the unique index to prevent cross-tenant key collisions.",
                        mt.column
                    )),
                );
            }
        }
    }
}
