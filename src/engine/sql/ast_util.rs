use crate::config::SqlDialectKind;
use sqlparser::ast::{
    DataType, ExactNumberInfo, Expr, IndexColumn, ObjectName, SetExpr, Spanned, Statement,
    TimezoneInfo,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Span;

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
