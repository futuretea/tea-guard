use super::ast_util::{
    collect_expr_column_refs, index_col_name, index_col_order, non_zero_line, normalize_data_type,
};
use super::catalog::{
    build_fk_state, insert_column, parse_column_option_flags, recompute_primary_key_state,
    CheckConstraintState, IndexColOrder, IndexState, TableState,
};
use sqlparser::ast::{
    AlterColumnOperation, AlterTableOperation, ColumnOption, ConstraintUsingIndex, DataType, Ident,
    IndexColumn, Spanned, TableConstraint,
};

pub(super) fn apply_alter_op(
    table: &mut TableState,
    file: &str,
    line: usize,
    op: &AlterTableOperation,
) {
    match op {
        AlterTableOperation::AddColumn {
            if_not_exists,
            column_def,
            ..
        } => {
            let key = column_def.name.value.to_ascii_lowercase();
            if !(*if_not_exists && table.columns.contains_key(&key)) {
                let col_line = non_zero_line(column_def.span()).unwrap_or(line);
                insert_column(table, file, col_line, column_def);
            }
        }
        AlterTableOperation::AddConstraint { constraint, .. } => {
            apply_table_constraint(table, file, line, constraint);
        }
        AlterTableOperation::DropColumn { column_names, .. } => drop_columns(table, column_names),
        AlterTableOperation::RenameColumn {
            old_column_name,
            new_column_name,
        } => rename_column(table, old_column_name, new_column_name),
        AlterTableOperation::ModifyColumn {
            col_name,
            data_type,
            options,
            ..
        } => update_mysql_column(table, col_name, col_name, data_type, options, file, line),
        AlterTableOperation::ChangeColumn {
            old_name,
            new_name,
            data_type,
            options,
            ..
        } => update_mysql_column(table, old_name, new_name, data_type, options, file, line),
        AlterTableOperation::AlterColumn { column_name, op } => {
            apply_alter_column(table, column_name, op);
        }
        AlterTableOperation::DropPrimaryKey { .. } => drop_primary_key(table),
        AlterTableOperation::DropConstraint { name, .. } => drop_constraint(table, name),
        AlterTableOperation::DropForeignKey { name, .. } => drop_foreign_key(table, name),
        AlterTableOperation::DropIndex { name } => drop_table_index(table, name),
        _ => {}
    }
}

fn update_mysql_column(
    table: &mut TableState,
    old_name: &Ident,
    new_name: &Ident,
    data_type: &DataType,
    options: &[ColumnOption],
    file: &str,
    line: usize,
) {
    if !old_name.value.eq_ignore_ascii_case(&new_name.value) {
        rename_column(table, old_name, new_name);
    }
    let key = new_name.value.to_ascii_lowercase();
    let flags = parse_column_option_flags(options);
    if let Some(col) = table.columns.get_mut(&key) {
        col.display_name = new_name.value.clone();
        col.explicit_nullability = flags.explicit_nullability || col.is_primary_key;
        col.is_nullable = if col.is_primary_key || flags.is_primary_key {
            Some(false)
        } else {
            flags.is_nullable
        };
        col.has_comment = flags.has_comment;
        col.data_type_norm = normalize_data_type(data_type);
        col.defined_file = file.to_string();
        col.defined_line = line;
    }
    for opt in options {
        if let ColumnOption::Check(chk) = opt {
            let mut cols = collect_expr_column_refs(&chk.expr);
            if !cols.iter().any(|c| c == &key) {
                cols.push(key.clone());
            }
            table.check_constraints.push(CheckConstraintState {
                name: chk.name.as_ref().map(|i| i.value.to_ascii_lowercase()),
                columns: cols,
                expr: chk.expr.to_string(),
                defined_file: file.to_string(),
                defined_line: line,
            });
        }
    }
    if flags.is_primary_key {
        table.indexes.push(IndexState {
            name: None,
            columns: vec![key.clone()],
            col_orders: vec![IndexColOrder::default()],
            include: Vec::new(),
            method: None,
            unique: true,
            is_partial: false,
            predicate_norm: None,
            from_primary_key: true,
            defined_file: file.to_string(),
            defined_line: line,
        });
        recompute_primary_key_state(table);
    } else if flags.is_unique {
        table.indexes.push(IndexState {
            name: None,
            columns: vec![key],
            col_orders: vec![IndexColOrder::default()],
            include: Vec::new(),
            method: None,
            unique: true,
            is_partial: false,
            predicate_norm: None,
            from_primary_key: false,
            defined_file: file.to_string(),
            defined_line: line,
        });
    }
}

fn apply_alter_column(table: &mut TableState, column_name: &Ident, op: &AlterColumnOperation) {
    let key = column_name.value.to_ascii_lowercase();
    let Some(col) = table.columns.get_mut(&key) else {
        return;
    };
    match op {
        AlterColumnOperation::SetNotNull => {
            col.explicit_nullability = true;
            col.is_nullable = Some(false);
        }
        AlterColumnOperation::DropNotNull => {
            col.explicit_nullability = true;
            col.is_nullable = Some(true);
        }
        AlterColumnOperation::SetDataType { data_type, .. } => {
            col.data_type_norm = normalize_data_type(data_type);
        }
        _ => {}
    }
}

fn drop_primary_key(table: &mut TableState) {
    table.indexes.retain(|i| !i.from_primary_key);
    recompute_primary_key_state(table);
}

fn drop_constraint(table: &mut TableState, name: &Ident) {
    let cname = name.value.to_ascii_lowercase();
    table
        .indexes
        .retain(|i| i.name.as_deref() != Some(cname.as_str()));
    table
        .foreign_keys
        .retain(|fk| fk.name.as_deref() != Some(cname.as_str()));
    table
        .check_constraints
        .retain(|c| c.name.as_deref() != Some(cname.as_str()));
    recompute_primary_key_state(table);
}

fn drop_foreign_key(table: &mut TableState, name: &Ident) {
    let fname = name.value.to_ascii_lowercase();
    table
        .foreign_keys
        .retain(|fk| fk.name.as_deref() != Some(fname.as_str()));
}

fn drop_table_index(table: &mut TableState, name: &Ident) {
    let iname = name.value.to_ascii_lowercase();
    table.indexes.retain(|i| {
        i.name.as_deref().is_none_or(|n| {
            n != iname && n.rsplit_once('.').map(|(_, bare)| bare) != Some(iname.as_str())
        })
    });
}

fn drop_columns(table: &mut TableState, names: &[Ident]) {
    let dropped: Vec<String> = names.iter().map(|i| i.value.to_ascii_lowercase()).collect();
    for d in &dropped {
        table.columns.remove(d);
    }
    table.indexes.retain(|i| {
        !i.columns.iter().any(|c| dropped.contains(c))
            && !i.include.iter().any(|c| dropped.contains(c))
    });
    table
        .foreign_keys
        .retain(|fk| !fk.columns.iter().any(|c| dropped.contains(c)));
    table
        .check_constraints
        .retain(|c| !c.columns.iter().any(|col| dropped.contains(col)));
    recompute_primary_key_state(table);
}

fn rename_column(table: &mut TableState, old: &Ident, new: &Ident) {
    let old_key = old.value.to_ascii_lowercase();
    let new_key = new.value.to_ascii_lowercase();
    if let Some(mut col) = table.columns.remove(&old_key) {
        col.display_name = new.value.clone();
        table.columns.insert(new_key.clone(), col);
    }
    for idx in &mut table.indexes {
        for c in &mut idx.columns {
            if c == &old_key {
                *c = new_key.clone();
            }
        }
        for c in &mut idx.include {
            if c == &old_key {
                *c = new_key.clone();
            }
        }
    }
    for fk in &mut table.foreign_keys {
        for c in &mut fk.columns {
            if c == &old_key {
                *c = new_key.clone();
            }
        }
    }
    for chk in &mut table.check_constraints {
        for c in &mut chk.columns {
            if c == &old_key {
                *c = new_key.clone();
            }
        }
    }
}

fn extract_index_cols(cols: &[IndexColumn]) -> (Vec<String>, Vec<IndexColOrder>) {
    let names = cols.iter().map(index_col_name).collect();
    let orders = cols
        .iter()
        .map(|ic| {
            let (desc, nulls_first) = index_col_order(ic);
            IndexColOrder { desc, nulls_first }
        })
        .collect();
    (names, orders)
}

fn push_simple_index(
    table: &mut TableState,
    name: Option<String>,
    cols_and_orders: (Vec<String>, Vec<IndexColOrder>),
    method: Option<String>,
    unique: bool,
    from_pk: bool,
    loc: (&str, usize),
) {
    let (columns, col_orders) = cols_and_orders;
    if columns.is_empty() {
        return;
    }
    table.indexes.push(IndexState {
        name,
        columns,
        col_orders,
        include: Vec::new(),
        method,
        unique,
        is_partial: false,
        predicate_norm: None,
        from_primary_key: from_pk,
        defined_file: loc.0.to_string(),
        defined_line: loc.1,
    });
}

pub(super) fn apply_table_constraint(
    table: &mut TableState,
    file: &str,
    line: usize,
    constraint: &TableConstraint,
) {
    match constraint {
        TableConstraint::PrimaryKey(pk) => {
            let cols = extract_index_cols(&pk.columns);
            let name = pk.name.as_ref().map(|i| i.value.to_ascii_lowercase());
            push_simple_index(table, name, cols, None, true, true, (file, line));
            recompute_primary_key_state(table);
        }
        TableConstraint::Unique(uq) => {
            let cols = extract_index_cols(&uq.columns);
            let name = uq
                .name
                .as_ref()
                .or(uq.index_name.as_ref())
                .map(|i| i.value.to_ascii_lowercase());
            push_simple_index(table, name, cols, None, true, false, (file, line));
        }
        TableConstraint::Index(idx) => {
            let cols = extract_index_cols(&idx.columns);
            let name = idx.name.as_ref().map(|i| i.value.to_ascii_lowercase());
            let method = idx
                .index_type
                .as_ref()
                .map(|u| u.to_string().to_ascii_lowercase())
                .filter(|m| m != "btree");
            push_simple_index(table, name, cols, method, false, false, (file, line));
        }
        TableConstraint::PrimaryKeyUsingIndex(u) => promote_using_index(table, u, true),
        TableConstraint::UniqueUsingIndex(u) => promote_using_index(table, u, false),
        TableConstraint::Check(chk) => {
            table.check_constraints.push(CheckConstraintState {
                name: chk.name.as_ref().map(|i| i.value.to_ascii_lowercase()),
                columns: collect_expr_column_refs(&chk.expr),
                expr: chk.expr.to_string(),
                defined_file: file.to_string(),
                defined_line: line,
            });
        }
        TableConstraint::ForeignKey(fk) => {
            let cols: Vec<String> = fk
                .columns
                .iter()
                .map(|c| c.value.to_ascii_lowercase())
                .collect();
            if !cols.is_empty() {
                table
                    .foreign_keys
                    .push(build_fk_state(cols, fk, None, file, line));
            }
        }
        _ => {}
    }
}

fn promote_using_index(table: &mut TableState, using_idx: &ConstraintUsingIndex, as_pk: bool) {
    let target = using_idx.index_name.value.to_ascii_lowercase();
    let new_name = using_idx
        .name
        .as_ref()
        .map(|i| i.value.to_ascii_lowercase());
    for idx in &mut table.indexes {
        let matches = idx.name.as_deref().is_some_and(|n| {
            n == target || n.rsplit_once('.').map(|(_, bare)| bare) == Some(target.as_str())
        });
        if matches {
            idx.unique = true;
            if as_pk {
                idx.from_primary_key = true;
            }
            if let Some(cname) = &new_name {
                idx.name = Some(cname.clone());
            }
        }
    }
    if as_pk {
        recompute_primary_key_state(table);
    }
}
