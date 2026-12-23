use super::ast_util::{canonical_table_str, clean_ident_str};
use super::catalog::{ForeignKeyState, IndexColOrder, IndexState, SchemaCatalog, TableState};
use crate::config::{SqlConfig, SqlMultiTenantConfig};
use crate::model::{Diagnostic, EngineKind};
use sqlparser::ast::ReferentialAction;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(super) fn check_integrity_rules(
    catalog: &SchemaCatalog,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let forbid_all_fks = cfg.forbid_foreign_keys_on.iter().any(|t| t.trim() == "*");
    let forbidden_fk_tables: HashSet<String> = cfg
        .forbid_foreign_keys_on
        .iter()
        .filter(|t| t.trim() != "*")
        .map(|t| canonical_table_str(t))
        .collect();

    for (tkey, table) in &catalog.tables {
        if cfg.check_foreign_key_integrity {
            check_table_fk_integrity(catalog, table, cfg, diags);
        }
        if cfg.require_foreign_key_index {
            check_table_fk_indexes(table, cfg, diags);
        }
        if cfg.forbid_cascade_delete {
            check_table_cascade_delete(table, cfg, diags);
        }
        if cfg.forbid_cascade_update {
            check_table_cascade_update(table, cfg, diags);
        }
        if cfg.forbid_redundant_indexes {
            check_table_redundant_indexes(table, cfg, diags);
        }
        if cfg.forbid_check_constraints {
            check_table_check_constraints(table, cfg, diags);
        }
        if cfg.forbid_composite_foreign_keys {
            check_table_composite_fks(table, cfg, diags);
        }
        if forbid_all_fks || forbidden_fk_tables.contains(tkey) {
            check_table_forbidden_fks(table, cfg, diags);
        }
    }
    if cfg.forbid_fk_cycles {
        check_fk_cycles(catalog, cfg, diags);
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

fn check_table_cascade_update(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for fk in &table.foreign_keys {
        if fk.on_update == Some(ReferentialAction::Cascade) {
            diags.push(
                Diagnostic::new(
                    "sql/cascade-update",
                    EngineKind::Sql,
                    cfg.severity,
                    &fk.defined_file,
                    fk.defined_line,
                    format!(
                        "Foreign key '{}({})' -> '{}' uses `ON UPDATE CASCADE`",
                        table.display_name,
                        fk.columns.join(", "),
                        fk.ref_table_display
                    ),
                )
                .with_hint("Avoid cascading key rewrites; prefer `ON UPDATE RESTRICT` or `NO ACTION`."),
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

fn check_table_check_constraints(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for chk in &table.check_constraints {
        let label = match &chk.name {
            Some(n) => format!("CHECK constraint '{n}' ({})", chk.expr),
            None => format!("CHECK constraint ({})", chk.expr),
        };
        diags.push(
            Diagnostic::new(
                "sql/check-constraint",
                EngineKind::Sql,
                cfg.severity,
                &chk.defined_file,
                chk.defined_line,
                format!("Table '{}' defines forbidden {label}", table.display_name),
            )
            .with_hint("Enforce domain invariants in application logic or add an explicit justified ignore."),
        );
    }
}

fn check_table_composite_fks(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for fk in &table.foreign_keys {
        if fk.columns.len() > 1 {
            diags.push(
                Diagnostic::new(
                    "sql/composite-foreign-key",
                    EngineKind::Sql,
                    cfg.severity,
                    &fk.defined_file,
                    fk.defined_line,
                    format!(
                        "Table '{}' defines forbidden composite foreign key ({}) -> '{}'",
                        table.display_name,
                        fk.columns.join(", "),
                        fk.ref_table_display
                    ),
                )
                .with_hint("Prefer single-column surrogate key references or application-level transactional checks."),
            );
        }
    }
}

fn check_table_forbidden_fks(table: &TableState, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    for fk in &table.foreign_keys {
        diags.push(
            Diagnostic::new(
                "sql/forbidden-foreign-key",
                EngineKind::Sql,
                cfg.severity,
                &fk.defined_file,
                fk.defined_line,
                format!(
                    "Foreign key '{}({})' -> '{}' is forbidden by `sql.forbid_foreign_keys_on`",
                    table.display_name,
                    fk.columns.join(", "),
                    fk.ref_table_display
                ),
            )
            .with_hint("Remove the foreign key constraint from this table or adjust `sql.forbid_foreign_keys_on`."),
        );
    }
}

fn canonical_cycle<'a>(slice: &[&'a str]) -> Vec<&'a str> {
    let min_pos = slice
        .iter()
        .enumerate()
        .min_by_key(|&(_, s)| *s)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let mut rotated = Vec::with_capacity(slice.len());
    rotated.extend_from_slice(&slice[min_pos..]);
    rotated.extend_from_slice(&slice[..min_pos]);
    rotated
}

fn dfs_fk_cycles<'a>(
    node: &'a str,
    edges: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    state: &mut HashMap<&'a str, u8>,
    stack: &mut Vec<&'a str>,
    cycles: &mut BTreeSet<Vec<&'a str>>,
) {
    state.insert(node, 1);
    stack.push(node);
    if let Some(nexts) = edges.get(node) {
        for &next in nexts {
            match state.get(next).copied().unwrap_or(0) {
                1 => {
                    if let Some(pos) = stack.iter().position(|&s| s == next) {
                        cycles.insert(canonical_cycle(&stack[pos..]));
                    }
                }
                0 => dfs_fk_cycles(next, edges, state, stack, cycles),
                _ => {}
            }
        }
    }
    stack.pop();
    state.insert(node, 2);
}

fn check_fk_cycles(catalog: &SchemaCatalog, cfg: &SqlConfig, diags: &mut Vec<Diagnostic>) {
    let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (tkey, table) in &catalog.tables {
        let entry = edges.entry(tkey.as_str()).or_default();
        for fk in &table.foreign_keys {
            if fk.ref_table != *tkey && catalog.tables.contains_key(&fk.ref_table) {
                entry.insert(fk.ref_table.as_str());
            }
        }
    }
    let mut state: HashMap<&str, u8> = HashMap::new();
    let mut stack: Vec<&str> = Vec::new();
    let mut cycles: BTreeSet<Vec<&str>> = BTreeSet::new();
    for &node in edges.keys() {
        if state.get(node).copied().unwrap_or(0) == 0 {
            dfs_fk_cycles(node, &edges, &mut state, &mut stack, &mut cycles);
        }
    }
    for cycle in cycles {
        let first = cycle[0];
        let next = cycle[1 % cycle.len()];
        let (file, line) = catalog
            .tables
            .get(first)
            .map(|t| {
                t.foreign_keys
                    .iter()
                    .find(|fk| fk.ref_table == next)
                    .map(|fk| (fk.defined_file.as_str(), fk.defined_line))
                    .unwrap_or((t.defined_file.as_str(), t.defined_line))
            })
            .unwrap_or(("", 1));
        let mut path: Vec<String> = cycle
            .iter()
            .map(|&k| {
                catalog
                    .tables
                    .get(k)
                    .map(|t| t.display_name.clone())
                    .unwrap_or_else(|| k.to_string())
            })
            .collect();
        if let Some(head) = path.first().cloned() {
            path.push(head);
        }
        diags.push(
            Diagnostic::new(
                "sql/fk-cycle",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!("Cross-table foreign key cycle detected: {}", path.join(" -> ")),
            )
            .with_hint("Break the circular foreign key dependency (self-references are allowed)."),
        );
    }
}
