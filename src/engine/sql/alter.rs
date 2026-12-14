use super::catalog::{
    apply_table_constraint, insert_column, non_zero_line, parse_column_option_flags,
    recompute_primary_key_state, IndexState, TableState,
};
use sqlparser::ast::{AlterColumnOperation, AlterTableOperation, ColumnOption, Ident, Spanned};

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
            apply_table_constraint(table, constraint);
        }
        AlterTableOperation::DropColumn { column_names, .. } => drop_columns(table, column_names),
        AlterTableOperation::RenameColumn {
            old_column_name,
            new_column_name,
        } => rename_column(table, old_column_name, new_column_name),
        AlterTableOperation::ModifyColumn {
            col_name, options, ..
        } => update_mysql_column(table, col_name, col_name, options, file, line),
        AlterTableOperation::ChangeColumn {
            old_name,
            new_name,
            options,
            ..
        } => update_mysql_column(table, old_name, new_name, options, file, line),
        AlterTableOperation::AlterColumn { column_name, op } => {
            apply_alter_column(table, column_name, op);
        }
        AlterTableOperation::DropPrimaryKey { .. } => drop_primary_key(table),
        AlterTableOperation::DropConstraint { name, .. } => drop_constraint(table, name),
        AlterTableOperation::DropIndex { name } => drop_table_index(table, name),
        _ => {}
    }
}

fn update_mysql_column(
    table: &mut TableState,
    old_name: &Ident,
    new_name: &Ident,
    options: &[ColumnOption],
    file: &str,
    line: usize,
) {
    if !old_name.value.eq_ignore_ascii_case(&new_name.value) {
        rename_column(table, old_name, new_name);
    }
    let key = new_name.value.to_ascii_lowercase();
    let (explicit_null, is_pk, is_unique, has_comment) = parse_column_option_flags(options);
    if let Some(col) = table.columns.get_mut(&key) {
        col.display_name = new_name.value.clone();
        col.explicit_nullability = explicit_null || col.is_primary_key;
        col.has_comment = has_comment;
        col.defined_file = file.to_string();
        col.defined_line = line;
    }
    if is_pk {
        table.indexes.push(IndexState {
            name: None,
            columns: vec![key.clone()],
            unique: true,
            is_partial: false,
            from_primary_key: true,
        });
        recompute_primary_key_state(table);
    } else if is_unique {
        table.indexes.push(IndexState {
            name: None,
            columns: vec![key],
            unique: true,
            is_partial: false,
            from_primary_key: false,
        });
    }
}

fn apply_alter_column(table: &mut TableState, column_name: &Ident, op: &AlterColumnOperation) {
    let key = column_name.value.to_ascii_lowercase();
    if let Some(col) = table.columns.get_mut(&key) {
        if matches!(
            op,
            AlterColumnOperation::SetNotNull | AlterColumnOperation::DropNotNull
        ) {
            col.explicit_nullability = true;
        }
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
    recompute_primary_key_state(table);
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
    table
        .indexes
        .retain(|i| !i.columns.iter().any(|c| dropped.contains(c)));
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
    }
}
