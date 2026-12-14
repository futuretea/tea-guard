use super::alter::apply_alter_op;
use crate::config::SqlDialectKind;
use sqlparser::ast::{
    AlterTable, AlterTableOperation, ColumnDef, ColumnOption, CommentDef, CommentObject,
    CreateIndex, CreateTable, CreateTableOptions, Expr, IndexColumn, ObjectName, ObjectType,
    RenameTableNameKind, Spanned, SqlOption, Statement, TableConstraint,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Span;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone)]
pub(super) struct ColumnState {
    pub(super) display_name: String,
    pub(super) explicit_nullability: bool,
    pub(super) is_primary_key: bool,
    pub(super) has_comment: bool,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
}

#[derive(Debug, Clone)]
pub(super) struct IndexState {
    pub(super) name: Option<String>,
    pub(super) columns: Vec<String>,
    pub(super) unique: bool,
    pub(super) is_partial: bool,
    pub(super) from_primary_key: bool,
}

#[derive(Debug, Clone)]
pub(super) struct TableState {
    pub(super) display_name: String,
    pub(super) defined_file: String,
    pub(super) defined_line: usize,
    pub(super) columns: BTreeMap<String, ColumnState>,
    pub(super) has_primary_key: bool,
    pub(super) has_comment: bool,
    pub(super) indexes: Vec<IndexState>,
}

#[derive(Debug, Default)]
pub(super) struct SchemaCatalog {
    pub(super) tables: BTreeMap<String, TableState>,
}

pub(super) fn parse_sql(
    dialect: SqlDialectKind,
    content: &str,
) -> Result<Vec<Statement>, String> {
    let d: Box<dyn Dialect> = match dialect {
        SqlDialectKind::Generic => Box::new(GenericDialect {}),
        SqlDialectKind::Postgresql => Box::new(PostgreSqlDialect {}),
        SqlDialectKind::Mysql => Box::new(MySqlDialect {}),
        SqlDialectKind::Sqlite => Box::new(SQLiteDialect {}),
    };
    Parser::parse_sql(d.as_ref(), content).map_err(|e| e.to_string())
}

pub(super) fn non_zero_line(span: Span) -> Option<usize> {
    (span.start.line > 0).then_some(span.start.line as usize)
}

pub(super) fn stmt_start_line(stmt: &Statement) -> usize {
    if let Some(line) = non_zero_line(stmt.span()) {
        return line;
    }
    if let Statement::Drop { names, .. } = stmt {
        if let Some(line) = names.iter().filter_map(|n| non_zero_line(n.span())).min() {
            return line;
        }
    }
    1
}

pub(super) fn canonical_table_str(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .split('.')
        .map(|s| s.trim().trim_matches(['"', '`', '[', ']']).to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(".");
    cleaned.strip_prefix("public.").unwrap_or(&cleaned).to_string()
}

pub(super) fn object_name_parts(name: &ObjectName) -> Vec<String> {
    name.0
        .iter()
        .filter_map(|p| p.as_ident().map(|id| id.value.to_ascii_lowercase()))
        .collect()
}

pub(super) fn canonical_table_name(name: &ObjectName) -> String {
    let joined = object_name_parts(name).join(".");
    joined.strip_prefix("public.").unwrap_or(&joined).to_string()
}

pub(super) fn display_object_name(name: &ObjectName) -> String {
    name.0
        .iter()
        .filter_map(|p| p.as_ident().map(|id| id.value.as_str()))
        .collect::<Vec<_>>()
        .join(".")
}

fn table_schema_prefix(tkey: &str) -> Option<&str> {
    tkey.rsplit_once('.').map(|(schema, _)| schema)
}

fn qualify_index_name(tkey: &str, raw_name: &str) -> String {
    if raw_name.contains('.') {
        raw_name.to_string()
    } else if let Some(schema) = table_schema_prefix(tkey) {
        format!("{schema}.{raw_name}")
    } else {
        raw_name.to_string()
    }
}

fn index_col_name(ic: &IndexColumn) -> String {
    match &ic.column.expr {
        Expr::Identifier(id) => id.value.to_ascii_lowercase(),
        Expr::CompoundIdentifier(ids) => ids
            .last()
            .map(|id| id.value.to_ascii_lowercase())
            .unwrap_or_else(|| ic.column.expr.to_string().to_ascii_lowercase()),
        other => other.to_string().to_ascii_lowercase(),
    }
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
            Statement::CreateIndex(ci) => self.apply_create_index(ci),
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
        let mut table = TableState {
            display_name: display_object_name(&ct.name),
            defined_file: file.to_string(),
            defined_line: line,
            columns: BTreeMap::new(),
            has_primary_key: false,
            has_comment: create_table_has_comment(ct),
            indexes: Vec::new(),
        };
        for col in &ct.columns {
            let col_line = non_zero_line(col.span()).unwrap_or(line);
            insert_column(&mut table, file, col_line, col);
        }
        for constraint in &ct.constraints {
            apply_table_constraint(&mut table, constraint);
        }
        self.tables.insert(key, table);
    }

    fn apply_create_index(&mut self, ci: &CreateIndex) {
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
        if !cols.is_empty() {
            table.indexes.push(IndexState {
                name: idx_name,
                columns: cols,
                unique: ci.unique,
                is_partial: ci.predicate.is_some(),
                from_primary_key: false,
            });
        }
    }

    fn apply_alter_table(&mut self, file: &str, line: usize, at: &AlterTable) {
        let mut tkey = canonical_table_name(&at.name);
        for op in &at.operations {
            match op {
                AlterTableOperation::RenameTable { table_name } => {
                    let new_obj = match table_name {
                        RenameTableNameKind::As(n) | RenameTableNameKind::To(n) => n,
                    };
                    let new_parts = object_name_parts(new_obj);
                    let raw_new = canonical_table_name(new_obj);
                    let raw_disp = display_object_name(new_obj);
                    let (new_key, new_disp) = if new_parts.len() == 1 {
                        if let Some(schema) = table_schema_prefix(&tkey) {
                            (format!("{schema}.{raw_new}"), format!("{schema}.{raw_disp}"))
                        } else {
                            (raw_new, raw_disp)
                        }
                    } else {
                        (raw_new, raw_disp)
                    };
                    if let Some(mut tbl) = self.tables.remove(&tkey) {
                        tbl.display_name = new_disp;
                        self.tables.insert(new_key.clone(), tbl);
                        tkey = new_key;
                    }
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
                        tbl.indexes
                            .retain(|i| i.name.as_ref().is_none_or(|n| !drop_names.contains(n)));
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

pub(super) fn parse_column_option_flags(options: &[ColumnOption]) -> (bool, bool, bool, bool) {
    let (mut explicit_null, mut is_pk, mut is_unique, mut has_comment) =
        (false, false, false, false);
    for opt in options {
        match opt {
            ColumnOption::Null | ColumnOption::NotNull => explicit_null = true,
            ColumnOption::PrimaryKey(_) => {
                is_pk = true;
                explicit_null = true;
            }
            ColumnOption::Unique(_) => is_unique = true,
            ColumnOption::Comment(text) if !text.trim().is_empty() => has_comment = true,
            _ => {}
        }
    }
    (explicit_null, is_pk, is_unique, has_comment)
}

pub(super) fn insert_column(table: &mut TableState, file: &str, line: usize, col: &ColumnDef) {
    let key = col.name.value.to_ascii_lowercase();
    let opts: Vec<ColumnOption> = col.options.iter().map(|o| o.option.clone()).collect();
    let (explicit_nullability, is_pk, is_unique, has_comment) = parse_column_option_flags(&opts);

    if is_pk {
        table.has_primary_key = true;
        table.indexes.push(IndexState {
            name: None,
            columns: vec![key.clone()],
            unique: true,
            is_partial: false,
            from_primary_key: true,
        });
    } else if is_unique {
        let uq_name = col.options.iter().find_map(|o| {
            matches!(o.option, ColumnOption::Unique(_))
                .then(|| o.name.as_ref().map(|i| i.value.to_ascii_lowercase()))
                .flatten()
        });
        table.indexes.push(IndexState {
            name: uq_name,
            columns: vec![key.clone()],
            unique: true,
            is_partial: false,
            from_primary_key: false,
        });
    }

    table.columns.insert(
        key,
        ColumnState {
            display_name: col.name.value.clone(),
            explicit_nullability,
            is_primary_key: is_pk,
            has_comment,
            defined_file: file.to_string(),
            defined_line: line,
        },
    );
}

pub(super) fn apply_table_constraint(table: &mut TableState, constraint: &TableConstraint) {
    match constraint {
        TableConstraint::PrimaryKey(pk) => {
            let cols: Vec<String> = pk.columns.iter().map(index_col_name).collect();
            if !cols.is_empty() {
                table.indexes.push(IndexState {
                    name: pk.name.as_ref().map(|i| i.value.to_ascii_lowercase()),
                    columns: cols,
                    unique: true,
                    is_partial: false,
                    from_primary_key: true,
                });
                recompute_primary_key_state(table);
            }
        }
        TableConstraint::Unique(uq) => {
            let cols: Vec<String> = uq.columns.iter().map(index_col_name).collect();
            if !cols.is_empty() {
                table.indexes.push(IndexState {
                    name: uq
                        .name
                        .as_ref()
                        .or(uq.index_name.as_ref())
                        .map(|i| i.value.to_ascii_lowercase()),
                    columns: cols,
                    unique: true,
                    is_partial: false,
                    from_primary_key: false,
                });
            }
        }
        TableConstraint::Index(idx) => {
            let cols: Vec<String> = idx.columns.iter().map(index_col_name).collect();
            if !cols.is_empty() {
                table.indexes.push(IndexState {
                    name: idx.name.as_ref().map(|i| i.value.to_ascii_lowercase()),
                    columns: cols,
                    unique: false,
                    is_partial: false,
                    from_primary_key: false,
                });
            }
        }
        _ => {}
    }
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
        }
    }
}
