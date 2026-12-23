use super::alter::{apply_alter_op, apply_table_constraint};
use super::ast_util::{
    canonical_table_name, collect_expr_column_refs, display_object_name, index_col_name,
    index_col_order, non_zero_line, normalize_data_type, normalize_predicate_expr,
    object_name_parts, qualify_index_name, stmt_start_line, table_schema_prefix,
};
use sqlparser::ast::{
    AlterTable, AlterTableOperation, ColumnDef, ColumnOption, CommentDef, CommentObject,
    CreateIndex, CreateTable, CreateTableOptions, ForeignKeyConstraint, ObjectName, ObjectType,
    ReferentialAction, RenameTableNameKind, Spanned, SqlOption, SqliteTableOption, Statement,
};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone)]
pub(super) struct ColumnState {
    pub(super) display_name: String,
    pub(super) explicit_nullability: bool,
    pub(super) is_nullable: Option<bool>,
    pub(super) is_primary_key: bool,
    pub(super) has_comment: bool,
    pub(super) data_type_norm: String,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct IndexColOrder {
    pub(super) desc: bool,
    pub(super) nulls_first: Option<bool>,
}

#[derive(Debug, Clone)]
pub(super) struct IndexState {
    pub(super) name: Option<String>,
    pub(super) columns: Vec<String>,
    pub(super) col_orders: Vec<IndexColOrder>,
    pub(super) include: Vec<String>,
    pub(super) method: Option<String>,
    pub(super) unique: bool,
    pub(super) is_partial: bool,
    pub(super) predicate_norm: Option<String>,
    pub(super) from_primary_key: bool,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
}

#[derive(Debug, Clone)]
pub(super) struct ForeignKeyState {
    pub(super) name: Option<String>,
    pub(super) columns: Vec<String>,
    pub(super) ref_table: String,
    pub(super) ref_table_display: String,
    pub(super) ref_columns: Vec<String>,
    pub(super) on_delete: Option<ReferentialAction>,
    pub(super) on_update: Option<ReferentialAction>,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
}

#[derive(Debug, Clone)]
pub(super) struct CheckConstraintState {
    pub(super) name: Option<String>,
    pub(super) columns: Vec<String>,
    pub(super) expr: String,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
}

#[derive(Debug, Clone)]
pub(super) struct TableState {
    pub(super) display_name: String,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
    pub(super) columns: BTreeMap<String, ColumnState>,
    pub(super) has_primary_key: bool,
    pub(super) has_comment: bool,
    pub(super) is_strict: bool,
    pub(super) indexes: Vec<IndexState>,
    pub(super) foreign_keys: Vec<ForeignKeyState>,
    pub(super) check_constraints: Vec<CheckConstraintState>,
}

#[derive(Debug, Default)]
pub(super) struct SchemaCatalog {
    pub(super) tables: BTreeMap<String, TableState>,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ColumnOptionFlags {
    pub(super) explicit_nullability: bool,
    pub(super) is_nullable: Option<bool>,
    pub(super) is_primary_key: bool,
    pub(super) is_unique: bool,
    pub(super) has_comment: bool,
}

fn comment_def_non_empty(def: &CommentDef) -> bool {
    let text = match def {
        CommentDef::WithEq(s) | CommentDef::WithoutEq(s) => s,
    };
    !text.trim().is_empty()
}

fn create_table_has_comment(ct: &CreateTable) -> bool {
    if ct.comment.as_ref().is_some_and(comment_def_non_empty) {
        return true;
    }
    let opts = match &ct.table_options {
        CreateTableOptions::With(v)
        | CreateTableOptions::Options(v)
        | CreateTableOptions::Plain(v)
        | CreateTableOptions::TableProperties(v) => v.as_slice(),
        CreateTableOptions::None => &[],
    };
    opts.iter()
        .any(|opt| matches!(opt, SqlOption::Comment(def) if comment_def_non_empty(def)))
}

impl SchemaCatalog {
    pub(super) fn apply_statement(&mut self, file: &str, stmt: &Statement) {
        let line = stmt_start_line(stmt);
        match stmt {
            Statement::CreateTable(ct) => self.apply_create_table(file, line, ct),
            Statement::CreateIndex(ci) => self.apply_create_index(file, line, ci),
            Statement::AlterTable(at) => self.apply_alter_table(file, line, at),
            Statement::Drop {
                object_type,
                names,
                table,
                temporary,
                ..
            } => self.apply_drop(*object_type, names, table.as_ref(), *temporary),
            Statement::Comment {
                object_type,
                object_name,
                comment,
                ..
            } => self.apply_comment(*object_type, object_name, comment.as_deref()),
            _ => {}
        }
    }

    fn apply_create_table(&mut self, file: &str, line: usize, ct: &CreateTable) {
        // Session-scoped temporary tables and declarative partitions do not define standalone persistent tables.
        if ct.temporary || ct.partition_of.is_some() {
            return;
        }
        let key = canonical_table_name(&ct.name);
        if key.is_empty() || (ct.if_not_exists && self.tables.contains_key(&key)) {
            return;
        }
        let is_strict = ct
            .sqlite_table_options
            .options
            .contains(&SqliteTableOption::Strict);
        let mut table = TableState {
            display_name: display_object_name(&ct.name),
            defined_file: file.to_string(),
            defined_line: line,
            columns: BTreeMap::new(),
            has_primary_key: false,
            has_comment: create_table_has_comment(ct),
            is_strict,
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            check_constraints: Vec::new(),
        };
        for col in &ct.columns {
            let col_line = non_zero_line(col.span()).unwrap_or(line);
            insert_column(&mut table, file, col_line, col);
        }
        for constraint in &ct.constraints {
            let c_line = non_zero_line(constraint.span()).unwrap_or(line);
            apply_table_constraint(&mut table, file, c_line, constraint);
        }
        self.tables.insert(key, table);
    }

    fn apply_create_index(&mut self, file: &str, line: usize, ci: &CreateIndex) {
        let tkey = canonical_table_name(&ci.table_name);
        let Some(table) = self.tables.get_mut(&tkey) else {
            return;
        };
        let idx_name = ci
            .name
            .as_ref()
            .map(|n| qualify_index_name(&tkey, &canonical_table_name(n)));
        if ci.if_not_exists
            && idx_name
                .as_ref()
                .is_some_and(|n| table.indexes.iter().any(|i| i.name.as_deref() == Some(n)))
        {
            return;
        }
        let cols: Vec<String> = ci.columns.iter().map(index_col_name).collect();
        let col_orders: Vec<IndexColOrder> = ci
            .columns
            .iter()
            .map(|ic| {
                let (desc, nulls_first) = index_col_order(ic);
                IndexColOrder { desc, nulls_first }
            })
            .collect();
        if !cols.is_empty() {
            let predicate_norm = ci.predicate.as_ref().map(normalize_predicate_expr);
            let method = ci
                .using
                .as_ref()
                .map(|u| u.to_string().to_ascii_lowercase())
                .filter(|m| m != "btree");
            let include: Vec<String> = ci
                .include
                .iter()
                .map(|id| id.value.to_ascii_lowercase())
                .collect();
            table.indexes.push(IndexState {
                name: idx_name,
                columns: cols,
                col_orders,
                include,
                method,
                unique: ci.unique,
                is_partial: predicate_norm.is_some(),
                predicate_norm,
                from_primary_key: false,
                defined_file: file.to_string(),
                defined_line: line,
            });
        }
    }

    fn apply_alter_table(&mut self, file: &str, line: usize, at: &AlterTable) {
        let mut tkey = canonical_table_name(&at.name);
        for op in &at.operations {
            match op {
                AlterTableOperation::RenameTable { table_name } => {
                    tkey = self.rename_table(&tkey, table_name);
                }
                AlterTableOperation::RenameColumn {
                    old_column_name,
                    new_column_name,
                } => {
                    if let Some(table) = self.tables.get_mut(&tkey) {
                        let op_line = non_zero_line(op.span()).unwrap_or(line);
                        apply_alter_op(table, file, op_line, op);
                    }
                    self.rename_referenced_column(&tkey, old_column_name, new_column_name);
                }
                other => {
                    if let Some(table) = self.tables.get_mut(&tkey) {
                        let op_line = non_zero_line(other.span()).unwrap_or(line);
                        apply_alter_op(table, file, op_line, other);
                    }
                }
            }
        }
    }

    fn rename_referenced_column(
        &mut self,
        parent_key: &str,
        old_col: &sqlparser::ast::Ident,
        new_col: &sqlparser::ast::Ident,
    ) {
        let old_key = old_col.value.to_ascii_lowercase();
        let new_key = new_col.value.to_ascii_lowercase();
        for table in self.tables.values_mut() {
            for fk in &mut table.foreign_keys {
                if fk.ref_table == parent_key {
                    for rc in &mut fk.ref_columns {
                        if rc == &old_key {
                            *rc = new_key.clone();
                        }
                    }
                }
            }
        }
    }

    fn rename_table(&mut self, old_key: &str, table_name: &RenameTableNameKind) -> String {
        let new_obj = match table_name {
            RenameTableNameKind::As(n) | RenameTableNameKind::To(n) => n,
        };
        let new_parts = object_name_parts(new_obj);
        let raw_new = canonical_table_name(new_obj);
        let raw_disp = display_object_name(new_obj);
        let (new_key, new_disp) = if new_parts.len() == 1 {
            if let Some(schema) = table_schema_prefix(old_key) {
                (format!("{schema}.{raw_new}"), format!("{schema}.{raw_disp}"))
            } else {
                (raw_new, raw_disp)
            }
        } else {
            (raw_new, raw_disp)
        };
        let Some(mut tbl) = self.tables.remove(old_key) else {
            return old_key.to_string();
        };
        tbl.display_name = new_disp.clone();
        self.tables.insert(new_key.clone(), tbl);
        for table in self.tables.values_mut() {
            for fk in &mut table.foreign_keys {
                if fk.ref_table == old_key {
                    fk.ref_table = new_key.clone();
                    fk.ref_table_display = new_disp.clone();
                }
            }
        }
        new_key
    }

    fn apply_drop(
        &mut self,
        object_type: ObjectType,
        names: &[ObjectName],
        target_table: Option<&ObjectName>,
        temporary: bool,
    ) {
        if temporary {
            return;
        }
        match object_type {
            ObjectType::Table => {
                for n in names {
                    self.tables.remove(&canonical_table_name(n));
                }
            }
            ObjectType::Index => {
                let raw_drops: Vec<String> = names.iter().map(canonical_table_name).collect();
                if let Some(t) = target_table {
                    let tkey = canonical_table_name(t);
                    let drop_names: Vec<String> = raw_drops
                        .iter()
                        .map(|n| qualify_index_name(&tkey, n))
                        .collect();
                    if let Some(tbl) = self.tables.get_mut(&tkey) {
                        tbl.indexes.retain(|i| {
                            i.name.as_ref().is_none_or(|n| {
                                !drop_names.contains(n) && !raw_drops.contains(n)
                            })
                        });
                    }
                } else {
                    for tbl in self.tables.values_mut() {
                        tbl.indexes
                            .retain(|i| i.name.as_ref().is_none_or(|n| !raw_drops.contains(n)));
                    }
                }
            }
            _ => {}
        }
    }

    fn apply_comment(
        &mut self,
        object_type: CommentObject,
        object_name: &ObjectName,
        comment: Option<&str>,
    ) {
        let has_text = comment.is_some_and(|s| !s.trim().is_empty());
        match object_type {
            CommentObject::Table => {
                if let Some(tbl) = self.tables.get_mut(&canonical_table_name(object_name)) {
                    tbl.has_comment = has_text;
                }
            }
            CommentObject::Column => {
                let parts = object_name_parts(object_name);
                if parts.len() >= 2 {
                    let col = &parts[parts.len() - 1];
                    let raw_tbl = parts[..parts.len() - 1].join(".");
                    let tkey = raw_tbl.strip_prefix("public.").unwrap_or(&raw_tbl);
                    if let Some(tbl) = self.tables.get_mut(tkey) {
                        if let Some(c) = tbl.columns.get_mut(col) {
                            c.has_comment = has_text;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn parse_column_option_flags(options: &[ColumnOption]) -> ColumnOptionFlags {
    let mut flags = ColumnOptionFlags::default();
    for opt in options {
        match opt {
            ColumnOption::Null => {
                flags.explicit_nullability = true;
                flags.is_nullable = Some(true);
            }
            ColumnOption::NotNull => {
                flags.explicit_nullability = true;
                flags.is_nullable = Some(false);
            }
            ColumnOption::PrimaryKey(_) => {
                flags.is_primary_key = true;
                flags.explicit_nullability = true;
                flags.is_nullable = Some(false);
            }
            ColumnOption::Unique(_) => flags.is_unique = true,
            ColumnOption::Comment(text) if !text.trim().is_empty() => flags.has_comment = true,
            _ => {}
        }
    }
    flags
}

pub(super) fn build_fk_state(
    local_cols: Vec<String>,
    fk: &ForeignKeyConstraint,
    fallback_name: Option<String>,
    file: &str,
    line: usize,
) -> ForeignKeyState {
    let ref_cols: Vec<String> = fk
        .referred_columns
        .iter()
        .map(|id| id.value.to_ascii_lowercase())
        .collect();
    ForeignKeyState {
        name: fk
            .name
            .as_ref()
            .map(|id| id.value.to_ascii_lowercase())
            .or(fallback_name),
        columns: local_cols,
        ref_table: canonical_table_name(&fk.foreign_table),
        ref_table_display: display_object_name(&fk.foreign_table),
        ref_columns: ref_cols,
        on_delete: fk.on_delete,
        on_update: fk.on_update,
        defined_file: file.to_string(),
        defined_line: line,
    }
}

fn collect_column_constraints(
    table: &mut TableState,
    col_key: &str,
    col: &ColumnDef,
    file: &str,
    line: usize,
) {
    for opt_def in &col.options {
        match &opt_def.option {
            ColumnOption::ForeignKey(fk) => {
                let fallback_name = opt_def.name.as_ref().map(|i| i.value.to_ascii_lowercase());
                let local_cols = if fk.columns.is_empty() {
                    vec![col_key.to_string()]
                } else {
                    fk.columns
                        .iter()
                        .map(|c| c.value.to_ascii_lowercase())
                        .collect()
                };
                table
                    .foreign_keys
                    .push(build_fk_state(local_cols, fk, fallback_name, file, line));
            }
            ColumnOption::Check(chk) => {
                let name = chk
                    .name
                    .as_ref()
                    .or(opt_def.name.as_ref())
                    .map(|i| i.value.to_ascii_lowercase());
                let mut cols = collect_expr_column_refs(&chk.expr);
                if !cols.iter().any(|c| c == col_key) {
                    cols.push(col_key.to_string());
                }
                table.check_constraints.push(CheckConstraintState {
                    name,
                    columns: cols,
                    expr: chk.expr.to_string(),
                    defined_file: file.to_string(),
                    defined_line: line,
                });
            }
            _ => {}
        }
    }
}

pub(super) fn insert_column(table: &mut TableState, file: &str, line: usize, col: &ColumnDef) {
    let key = col.name.value.to_ascii_lowercase();
    let opts: Vec<ColumnOption> = col.options.iter().map(|o| o.option.clone()).collect();
    let flags = parse_column_option_flags(&opts);

    if flags.is_primary_key {
        let pk_name = col.options.iter().find_map(|o| {
            matches!(o.option, ColumnOption::PrimaryKey(_))
                .then(|| o.name.as_ref().map(|i| i.value.to_ascii_lowercase()))
                .flatten()
        });
        table.has_primary_key = true;
        table.indexes.push(IndexState {
            name: pk_name,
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
    } else if flags.is_unique {
        let uq_name = col.options.iter().find_map(|o| {
            matches!(o.option, ColumnOption::Unique(_))
                .then(|| o.name.as_ref().map(|i| i.value.to_ascii_lowercase()))
                .flatten()
        });
        table.indexes.push(IndexState {
            name: uq_name,
            columns: vec![key.clone()],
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

    collect_column_constraints(table, &key, col, file, line);

    table.columns.insert(
        key,
        ColumnState {
            display_name: col.name.value.clone(),
            explicit_nullability: flags.explicit_nullability,
            is_nullable: flags.is_nullable,
            is_primary_key: flags.is_primary_key,
            has_comment: flags.has_comment,
            data_type_norm: normalize_data_type(&col.data_type),
            defined_file: file.to_string(),
            defined_line: line,
        },
    );
}

pub(super) fn recompute_primary_key_state(table: &mut TableState) {
    let pk_cols: HashSet<&str> = table
        .indexes
        .iter()
        .filter(|i| i.from_primary_key)
        .flat_map(|i| i.columns.iter().map(String::as_str))
        .collect();
    table.has_primary_key = !pk_cols.is_empty();
    for (col_key, col) in &mut table.columns {
        col.is_primary_key = pk_cols.contains(col_key.as_str());
        if col.is_primary_key {
            col.explicit_nullability = true;
            col.is_nullable = Some(false);
        }
    }
}
