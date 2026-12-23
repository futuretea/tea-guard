use crate::config::SqlDialectKind;
use sqlparser::ast::{
    DataType, ExactNumberInfo, Expr, FunctionArg, FunctionArgExpr, FunctionArguments, InTarget,
    IndexColumn, ObjectName, OrderBySort, SetExpr, Spanned, Statement, TimezoneInfo,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Span;
use std::collections::BTreeSet;

pub(super) struct ParsedSqlFile {
    pub(super) statements: Vec<Statement>,
    pub(super) stripped_do_blocks: usize,
    pub(super) concurrent_drop_index_ordinals: BTreeSet<usize>,
}

impl ParsedSqlFile {
    pub(super) fn is_concurrent_drop_index_ordinal(&self, drop_index_ordinal: usize) -> bool {
        self.concurrent_drop_index_ordinals.contains(&drop_index_ordinal)
    }

    pub(super) fn total_statements(&self) -> usize {
        self.statements.len() + self.stripped_do_blocks
    }
}

pub(super) fn parse_sql(dialect: SqlDialectKind, content: &str) -> Result<Vec<Statement>, String> {
    parse_sql_with_meta(dialect, content).map(|p| p.statements)
}

pub(super) fn parse_sql_with_meta(
    dialect: SqlDialectKind,
    content: &str,
) -> Result<ParsedSqlFile, String> {
    let (buf, stripped_do_blocks, concurrent_drop_index_ordinals) =
        if dialect == SqlDialectKind::Postgresql {
            preprocess_pg_sql(content)
        } else {
            (String::new(), 0, BTreeSet::new())
        };
    let source = if dialect == SqlDialectKind::Postgresql { buf.as_str() } else { content };
    let d: Box<dyn Dialect> = match dialect {
        SqlDialectKind::Generic => Box::new(GenericDialect {}),
        SqlDialectKind::Postgresql => Box::new(PostgreSqlDialect {}),
        SqlDialectKind::Mysql => Box::new(MySqlDialect {}),
        SqlDialectKind::Sqlite => Box::new(SQLiteDialect {}),
    };
    let statements = Parser::parse_sql(d.as_ref(), source).map_err(|e| e.to_string())?;
    Ok(ParsedSqlFile { statements, stripped_do_blocks, concurrent_drop_index_ordinals })
}

/// Blank top-level PG `DO ... $tag$...$tag$;` blocks and `CONCURRENTLY` in `DROP INDEX CONCURRENTLY`
/// while preserving all newlines so line numbers stay exact.
fn preprocess_pg_sql(content: &str) -> (String, usize, BTreeSet<usize>) {
    let bytes = content.as_bytes();
    let mut out = bytes.to_vec();
    let (mut i, mut at_stmt_start, mut do_count, mut drop_idx_ord) = (0, true, 0usize, 0usize);
    let mut concurrent_drops = BTreeSet::new();
    while i < bytes.len() {
        let next = skip_ws_and_comments(bytes, i);
        if next != i {
            i = next;
            continue;
        }
        if at_stmt_start {
            if let Some(end) = match_pg_do_stmt(bytes, i) {
                for b in &mut out[i..end] { if *b != b'\n' { *b = b' '; } }
                do_count += 1;
                i = end;
                continue;
            }
            if let Some(after_idx) = match_pg_drop_index_head(bytes, i) {
                let ord = drop_idx_ord;
                drop_idx_ord += 1;
                let kw_start = skip_ws_and_comments(bytes, after_idx);
                if let Some(kw_end) = match_keyword(bytes, kw_start, b"CONCURRENTLY") {
                    for b in &mut out[kw_start..kw_end] { if *b != b'\n' { *b = b' '; } }
                    concurrent_drops.insert(ord);
                    i = kw_end;
                    at_stmt_start = false;
                    continue;
                }
            }
        }
        if bytes[i] == b';' {
            at_stmt_start = true;
            i += 1;
        } else {
            at_stmt_start = false;
            i = advance_non_comment_token(bytes, i);
        }
    }
    (String::from_utf8(out).unwrap_or_else(|_| content.to_string()), do_count, concurrent_drops)
}

fn match_pg_drop_index_head(bytes: &[u8], start: usize) -> Option<usize> {
    let after_drop = match_keyword(bytes, start, b"DROP")?;
    match_keyword(bytes, skip_ws_and_comments(bytes, after_drop), b"INDEX")
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i = skip_block_comment(bytes, i);
        } else {
            break;
        }
    }
    i
}

fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn advance_non_comment_token(bytes: &[u8], i: usize) -> usize {
    if (bytes[i] == b'e' || bytes[i] == b'E')
        && bytes.get(i + 1) == Some(&b'\'')
        && (i == 0 || !is_ident_byte(bytes[i - 1]))
    {
        return skip_single_quoted(bytes, i + 1, true).unwrap_or(bytes.len());
    }
    if bytes[i] == b'\'' {
        return skip_single_quoted(bytes, i, false).unwrap_or(bytes.len());
    }
    if bytes[i] == b'"' {
        return skip_double_quoted(bytes, i);
    }
    if bytes[i] == b'$' {
        if let Some(end) = skip_dollar_quoted(bytes, i) {
            return end;
        }
    }
    i + 1
}

fn skip_single_quoted(bytes: &[u8], start: usize, allow_backslash: bool) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        if allow_backslash && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn skip_double_quoted(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            if bytes.get(i + 1) == Some(&b'"') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn match_dollar_tag(bytes: &[u8], start: usize) -> Option<&[u8]> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut i = start + 1;
    if i < bytes.len() && bytes[i] == b'$' {
        return Some(&bytes[start..=i]);
    }
    if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        return None;
    }
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    (bytes.get(i) == Some(&b'$')).then(|| &bytes[start..=i])
}

fn skip_dollar_quoted(bytes: &[u8], start: usize) -> Option<usize> {
    let tag = match_dollar_tag(bytes, start)?;
    let mut i = start + tag.len();
    while i + tag.len() <= bytes.len() {
        if &bytes[i..i + tag.len()] == tag {
            return Some(i + tag.len());
        }
        i += 1;
    }
    None
}

fn match_keyword(bytes: &[u8], start: usize, kw: &[u8]) -> Option<usize> {
    let end = start + kw.len();
    if end > bytes.len() || !bytes[start..end].eq_ignore_ascii_case(kw) {
        return None;
    }
    if end < bytes.len() && is_ident_byte(bytes[end]) {
        return None;
    }
    Some(end)
}

fn skip_optional_language_clause(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = skip_ws_and_comments(bytes, start);
    let Some(after_kw) = match_keyword(bytes, i, b"LANGUAGE") else {
        return Some(i);
    };
    i = skip_ws_and_comments(bytes, after_kw);
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'\'' {
        skip_single_quoted(bytes, i, false)
    } else if bytes[i] == b'"' {
        Some(skip_double_quoted(bytes, i))
    } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
        while i < bytes.len() && is_ident_byte(bytes[i]) {
            i += 1;
        }
        Some(i)
    } else {
        None
    }
}

fn match_pg_do_stmt(bytes: &[u8], start: usize) -> Option<usize> {
    let after_do = match_keyword(bytes, start, b"DO")?;
    let mut i = skip_optional_language_clause(bytes, after_do)?;
    i = skip_ws_and_comments(bytes, i);
    if i >= bytes.len() {
        return None;
    }
    i = if bytes[i] == b'$' {
        skip_dollar_quoted(bytes, i)?
    } else if bytes[i] == b'\'' {
        skip_single_quoted(bytes, i, false)?
    } else {
        return None;
    };
    i = skip_optional_language_clause(bytes, i)?;
    i = skip_ws_and_comments(bytes, i);
    if i == bytes.len() {
        Some(i)
    } else if bytes[i] == b';' {
        Some(i + 1)
    } else {
        None
    }
}

pub(super) fn parse_predicate_norm(dialect: SqlDialectKind, raw: &str) -> Option<String> {
    let probe = format!("SELECT 1 WHERE {}", raw.trim());
    let stmts = parse_sql(dialect, &probe).ok()?;
    let Statement::Query(q) = stmts.first()? else {
        return None;
    };
    let SetExpr::Select(sel) = q.body.as_ref() else {
        return None;
    };
    sel.selection.as_ref().map(normalize_predicate_expr)
}

pub(super) fn normalize_predicate_expr(expr: &Expr) -> String {
    match expr {
        Expr::Nested(inner) => normalize_predicate_expr(inner),
        Expr::Identifier(id) => id.value.to_ascii_lowercase(),
        Expr::CompoundIdentifier(ids) => ids
            .iter()
            .map(|id| id.value.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join("."),
        Expr::IsNull(e) => format!("{} is null", normalize_predicate_expr(e)),
        Expr::IsNotNull(e) => format!("{} is not null", normalize_predicate_expr(e)),
        Expr::IsTrue(e) => format!("{} is true", normalize_predicate_expr(e)),
        Expr::IsFalse(e) => format!("{} is false", normalize_predicate_expr(e)),
        Expr::BinaryOp { left, op, right } => format!(
            "({} {} {})",
            normalize_predicate_expr(left),
            op.to_string().to_ascii_lowercase(),
            normalize_predicate_expr(right)
        ),
        Expr::UnaryOp { op, expr } => format!(
            "({} {})",
            op.to_string().to_ascii_lowercase(),
            normalize_predicate_expr(expr)
        ),
        Expr::Value(v) => v.to_string(),
        other => collapse_ws(&other.to_string().to_ascii_lowercase()),
    }
}

fn collapse_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

pub(super) fn clean_ident_str(raw: &str) -> String {
    raw.trim()
        .trim_matches(['"', '`', '[', ']'])
        .to_ascii_lowercase()
}

pub(super) fn canonical_table_str(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .split('.')
        .map(clean_ident_str)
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

pub(super) fn table_schema_prefix(tkey: &str) -> Option<&str> {
    tkey.rsplit_once('.').map(|(schema, _)| schema)
}

pub(super) fn qualify_index_name(tkey: &str, raw_name: &str) -> String {
    if raw_name.contains('.') {
        raw_name.to_string()
    } else if let Some(schema) = table_schema_prefix(tkey) {
        format!("{schema}.{raw_name}")
    } else {
        raw_name.to_string()
    }
}

pub(super) fn index_col_name(ic: &IndexColumn) -> String {
    match &ic.column.expr {
        Expr::Identifier(id) => id.value.to_ascii_lowercase(),
        Expr::CompoundIdentifier(ids) => ids
            .last()
            .map(|id| id.value.to_ascii_lowercase())
            .unwrap_or_else(|| ic.column.expr.to_string().to_ascii_lowercase()),
        other => other.to_string().to_ascii_lowercase(),
    }
}

pub(super) fn index_col_order(ic: &IndexColumn) -> (bool, Option<bool>) {
    let desc = matches!(ic.column.options.sort, Some(OrderBySort::Desc));
    (desc, ic.column.options.nulls_first)
}

pub(super) fn collect_expr_column_refs(expr: &Expr) -> Vec<String> {
    let mut cols = BTreeSet::new();
    visit_expr_idents(expr, &mut cols);
    cols.into_iter().collect()
}

fn visit_expr_idents(expr: &Expr, out: &mut BTreeSet<String>) {
    match expr {
        Expr::Identifier(id) => {
            out.insert(id.value.to_ascii_lowercase());
        }
        Expr::CompoundIdentifier(ids) => {
            if let Some(last) = ids.last() {
                out.insert(last.value.to_ascii_lowercase());
            }
        }
        Expr::Nested(e)
        | Expr::UnaryOp { expr: e, .. }
        | Expr::Cast { expr: e, .. }
        | Expr::IsNull(e)
        | Expr::IsNotNull(e)
        | Expr::IsTrue(e)
        | Expr::IsFalse(e) => visit_expr_idents(e, out),
        Expr::BinaryOp { left, right, .. } => {
            visit_expr_idents(left, out);
            visit_expr_idents(right, out);
        }
        Expr::Between { expr, low, high, .. } => {
            visit_expr_idents(expr, out);
            visit_expr_idents(low, out);
            visit_expr_idents(high, out);
        }
        Expr::In { expr, target, .. } => {
            visit_expr_idents(expr, out);
            if let InTarget::List(list) = target {
                for item in list {
                    visit_expr_idents(item, out);
                }
            }
        }
        Expr::Function(f) => visit_fn_arg_idents(&f.args, out),
        Expr::Case {
            operand,
            conditions,
            else_result,
            ..
        } => visit_case_idents(operand.as_deref(), conditions, else_result.as_deref(), out),
        _ => {}
    }
}

fn visit_case_idents(
    operand: Option<&Expr>,
    conditions: &[sqlparser::ast::CaseWhen],
    else_result: Option<&Expr>,
    out: &mut BTreeSet<String>,
) {
    if let Some(op) = operand {
        visit_expr_idents(op, out);
    }
    for cw in conditions {
        visit_expr_idents(&cw.condition, out);
        visit_expr_idents(&cw.result, out);
    }
    if let Some(el) = else_result {
        visit_expr_idents(el, out);
    }
}

fn visit_fn_arg_idents(args: &FunctionArguments, out: &mut BTreeSet<String>) {
    if let FunctionArguments::List(list) = args {
        for arg in &list.args {
            match arg {
                FunctionArg::Unnamed(FunctionArgExpr::Expr(e))
                | FunctionArg::Named {
                    arg: FunctionArgExpr::Expr(e),
                    ..
                } => visit_expr_idents(e, out),
                _ => {}
            }
        }
    }
}

pub(super) fn unwrap_data_type(dt: &DataType) -> &DataType {
    match dt {
        DataType::Collate(inner, _) | DataType::Zerofill(inner) => unwrap_data_type(inner),
        other => other,
    }
}

fn format_exact_number(prefix: &str, info: &ExactNumberInfo) -> String {
    match info {
        ExactNumberInfo::None => prefix.to_string(),
        ExactNumberInfo::Precision(p) => format!("{prefix}({p})"),
        ExactNumberInfo::PrecisionAndScale(p, s) => format!("{prefix}({p},{s})"),
    }
}

fn normalize_simple_type(dt: &DataType) -> Option<&'static str> {
    let name = match dt {
        DataType::Int(None) | DataType::Integer(None) | DataType::Int4(None) => "integer",
        DataType::BigInt(None) | DataType::Int8(None) => "bigint",
        DataType::SmallInt(None) | DataType::Int2(None) => "smallint",
        DataType::Bool | DataType::Boolean => "boolean",
        DataType::Text => "text",
        DataType::Uuid => "uuid",
        DataType::JSON => "json",
        DataType::JSONB => "jsonb",
        DataType::Real | DataType::Float4 => "real",
        DataType::DoublePrecision | DataType::Float8 => "double precision",
        _ => return None,
    };
    Some(name)
}

fn format_opt_precision(base: &str, prec: Option<u64>) -> String {
    match prec {
        Some(p) => format!("{base}({p})"),
        None => base.to_string(),
    }
}

pub(super) fn normalize_data_type(dt: &DataType) -> String {
    let inner = unwrap_data_type(dt);
    if let Some(simple) = normalize_simple_type(inner) {
        return simple.to_string();
    }
    match inner {
        DataType::Numeric(info) | DataType::Decimal(info) | DataType::Dec(info) => {
            format_exact_number("numeric", info)
        }
        DataType::Varchar(len) | DataType::CharacterVarying(len) | DataType::CharVarying(len) => {
            len.as_ref()
                .map_or_else(|| "varchar".into(), |l| format!("varchar({l})"))
        }
        DataType::Char(len) | DataType::Character(len) => len
            .as_ref()
            .map_or_else(|| "char".into(), |l| format!("char({l})")),
        DataType::Timestamp(prec, tz) => {
            let base = match tz {
                TimezoneInfo::WithTimeZone | TimezoneInfo::Tz => "timestamptz",
                TimezoneInfo::None | TimezoneInfo::WithoutTimeZone => "timestamp",
            };
            format_opt_precision(base, *prec)
        }
        DataType::TimestampNtz(prec) => format_opt_precision("timestamp", *prec),
        other => collapse_ws(&other.to_string().to_ascii_lowercase()),
    }
}
