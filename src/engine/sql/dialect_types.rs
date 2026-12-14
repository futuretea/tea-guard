use super::ast_util::{display_object_name, non_zero_line, object_name_parts, unwrap_data_type};
use crate::config::SqlConfig;
use crate::model::{Diagnostic, EngineKind};
use sqlparser::ast::{
    AlterColumnOperation, AlterTableOperation, ColumnDef, ColumnOption, CreateTable,
    CreateTableOptions, DataType, Expr, ObjectName, Spanned, SqlOption, SqliteTableOption,
    Statement, TimezoneInfo, Value,
};

#[derive(Clone, Copy)]
struct ColCtx<'a> {
    file: &'a str,
    line: usize,
    table_disp: &'a str,
    check_strict_type: bool,
}

pub(super) fn check_dialect_types_and_charset(
    file: &str,
    line: usize,
    stmt: &Statement,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    match stmt {
        Statement::CreateDatabase {
            default_charset,
            default_collation,
            ..
        } if cfg.require_utf8mb4 => {
            if let Some(cs) = default_charset {
                check_mysql_charset_value(file, line, cs, "database charset", cfg, diags);
            }
            if let Some(col) = default_collation {
                check_mysql_charset_value(file, line, col, "database collation", cfg, diags);
            }
        }
        Statement::CreateTable(ct) => {
            check_create_table_dialect(file, line, ct, cfg, diags);
        }
        Statement::AlterTable(at) => {
            let table_disp = display_object_name(&at.name);
            for op in &at.operations {
                let op_line = non_zero_line(op.span()).unwrap_or(line);
                check_alter_op_types(file, op_line, &table_disp, op, cfg, diags);
            }
        }
        _ => {}
    }
}

fn check_create_table_dialect(
    file: &str,
    line: usize,
    ct: &CreateTable,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let table_disp = display_object_name(&ct.name);
    if cfg.require_utf8mb4 {
        check_table_options_utf8mb4(file, line, ct, cfg, diags);
    }
    let check_strict =
        cfg.require_strict_tables && !ct.temporary && ct.partition_of.is_none() && ct.query.is_none();
    if check_strict
        && !ct
            .sqlite_table_options
            .options
            .contains(&SqliteTableOption::Strict)
    {
        diags.push(
            Diagnostic::new(
                "sql/non-strict-table",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!("SQLite table '{table_disp}' must declare `STRICT`"),
            )
            .with_hint("Append `STRICT` to `CREATE TABLE` to enforce SQLite 3.37+ column type checks."),
        );
    }
    for col in &ct.columns {
        let col_line = non_zero_line(col.span()).unwrap_or(line);
        let ctx = ColCtx {
            file,
            line: col_line,
            table_disp: &table_disp,
            check_strict_type: check_strict,
        };
        check_column_def_types(ctx, col, cfg, diags);
    }
}

fn check_table_options_utf8mb4(
    file: &str,
    line: usize,
    ct: &CreateTable,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let opts = match &ct.table_options {
        CreateTableOptions::With(v)
        | CreateTableOptions::Options(v)
        | CreateTableOptions::Plain(v)
        | CreateTableOptions::TableProperties(v) => v.as_slice(),
        CreateTableOptions::None => &[],
    };
    for opt in opts {
        if let SqlOption::KeyValue { key, value } = opt {
            let k = display_object_name(key).to_ascii_uppercase();
            let is_charset_opt = matches!(
                k.as_str(),
                "DEFAULT CHARSET"
                    | "CHARSET"
                    | "DEFAULT CHARACTER SET"
                    | "CHARACTER SET"
                    | "DEFAULT COLLATE"
                    | "COLLATE"
            );
            if is_charset_opt {
                let raw = expr_to_ident_or_str(value);
                check_mysql_charset_value(file, line, &raw, &k, cfg, diags);
            }
        }
    }
}

fn expr_to_ident_or_str(expr: &Expr) -> String {
    match expr {
        Expr::Identifier(id) => id.value.clone(),
        Expr::Value(v) => match &v.value {
            Value::SingleQuotedString(s) | Value::DoubleQuotedString(s) => s.clone(),
            _ => expr.to_string(),
        },
        other => other.to_string(),
    }
}

fn is_legacy_utf8(raw: &str) -> bool {
    let lower = raw.trim().trim_matches(['\'', '"', '`']).to_ascii_lowercase();
    lower == "utf8"
        || lower == "utf8mb3"
        || lower.starts_with("utf8_")
        || lower.starts_with("utf8mb3_")
}

fn check_mysql_charset_value(
    file: &str,
    line: usize,
    raw: &str,
    context: &str,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if is_legacy_utf8(raw) {
        diags.push(
            Diagnostic::new(
                "sql/legacy-utf8-charset",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!("MySQL {context} uses legacy 3-byte '{raw}' instead of `utf8mb4`"),
            )
            .with_hint("Use `utf8mb4` (e.g., `DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci`) to support full Unicode."),
        );
    }
}

fn check_column_def_types(
    ctx: ColCtx<'_>,
    col: &ColumnDef,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    check_data_type_rules(ctx, &col.name.value, &col.data_type, cfg, diags);
    if cfg.require_utf8mb4 {
        let opts: Vec<ColumnOption> = col.options.iter().map(|o| o.option.clone()).collect();
        check_column_options_utf8mb4(ctx.file, ctx.line, &opts, cfg, diags);
    }
}

fn check_column_options_utf8mb4(
    file: &str,
    line: usize,
    options: &[ColumnOption],
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for opt in options {
        match opt {
            ColumnOption::CharacterSet(n) => {
                check_mysql_charset_value(file, line, &display_object_name(n), "column charset", cfg, diags);
            }
            ColumnOption::Collation(n) => {
                check_mysql_charset_value(file, line, &display_object_name(n), "column collation", cfg, diags);
            }
            _ => {}
        }
    }
}

fn check_alter_op_types(
    file: &str,
    line: usize,
    table_disp: &str,
    op: &AlterTableOperation,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let ctx = ColCtx {
        file,
        line,
        table_disp,
        check_strict_type: cfg.require_strict_tables,
    };
    match op {
        AlterTableOperation::AddColumn { column_def, .. } => {
            check_column_def_types(ctx, column_def, cfg, diags);
        }
        AlterTableOperation::ModifyColumn {
            col_name,
            data_type,
            options,
            ..
        } => {
            check_data_type_rules(ctx, &col_name.value, data_type, cfg, diags);
            if cfg.require_utf8mb4 {
                check_column_options_utf8mb4(file, line, options, cfg, diags);
            }
        }
        AlterTableOperation::ChangeColumn {
            new_name,
            data_type,
            options,
            ..
        } => {
            check_data_type_rules(ctx, &new_name.value, data_type, cfg, diags);
            if cfg.require_utf8mb4 {
                check_column_options_utf8mb4(file, line, options, cfg, diags);
            }
        }
        AlterTableOperation::AlterColumn {
            column_name,
            op: AlterColumnOperation::SetDataType { data_type, .. },
        } => {
            check_data_type_rules(ctx, &column_name.value, data_type, cfg, diags);
        }
        _ => {}
    }
}

fn check_data_type_rules(
    ctx: ColCtx<'_>,
    col_name: &str,
    dt: &DataType,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let (file, line, table_disp) = (ctx.file, ctx.line, ctx.table_disp);
    if cfg.require_utf8mb4 {
        check_type_collation_utf8mb4(file, line, dt, cfg, diags);
    }
    let inner = unwrap_data_type(dt);
    if cfg.forbid_float_types && is_float_type(inner) {
        diags.push(
            Diagnostic::new(
                "sql/float-type",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!("Column '{table_disp}.{col_name}' uses approximate floating-point type `{inner}`"),
            )
            .with_hint("Use `NUMERIC`/`DECIMAL` or integer minor units for exact values, or add an explicit justified ignore."),
        );
    }
    if cfg.require_timestamptz && is_timestamp_without_tz(inner) {
        diags.push(
            Diagnostic::new(
                "sql/timestamp-without-tz",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!("Column '{table_disp}.{col_name}' uses `{inner}` without time zone"),
            )
            .with_hint("Use `TIMESTAMPTZ` (`TIMESTAMP WITH TIME ZONE`) for UTC-safe timestamps in PostgreSQL."),
        );
    }
    if ctx.check_strict_type && !is_valid_sqlite_strict_type(inner) {
        diags.push(
            Diagnostic::new(
                "sql/invalid-strict-type",
                EngineKind::Sql,
                cfg.severity,
                file,
                line,
                format!("Column '{table_disp}.{col_name}' uses `{inner}`, which is not a legal SQLite `STRICT` type"),
            )
            .with_hint("SQLite `STRICT` tables only allow `INT`, `INTEGER`, `REAL`, `TEXT`, `BLOB`, or `ANY` (store decimals as integer minor units or `TEXT`)."),
        );
    }
}

fn check_type_collation_utf8mb4(
    file: &str,
    line: usize,
    dt: &DataType,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    if let DataType::Collate(inner, col_name) = dt {
        check_mysql_charset_value(
            file,
            line,
            &display_object_name(col_name),
            "column collation",
            cfg,
            diags,
        );
        check_type_collation_utf8mb4(file, line, inner, cfg, diags);
    }
}

fn is_float_type(dt: &DataType) -> bool {
    matches!(
        dt,
        DataType::Float(_)
            | DataType::FloatUnsigned(_)
            | DataType::Float4
            | DataType::Float8
            | DataType::Float32
            | DataType::Float64
            | DataType::Real
            | DataType::RealUnsigned
            | DataType::Double(_)
            | DataType::DoubleUnsigned(_)
            | DataType::DoublePrecision
            | DataType::DoublePrecisionUnsigned
    )
}

fn is_timestamp_without_tz(dt: &DataType) -> bool {
    matches!(
        dt,
        DataType::Timestamp(_, TimezoneInfo::None | TimezoneInfo::WithoutTimeZone)
            | DataType::TimestampNtz(_)
    )
}

fn is_valid_sqlite_strict_type(dt: &DataType) -> bool {
    match dt {
        DataType::Int(None)
        | DataType::Integer(None)
        | DataType::Real
        | DataType::Text
        | DataType::Blob(None)
        | DataType::AnyType => true,
        DataType::Custom(name, mods) if mods.is_empty() => is_sqlite_strict_ident(name),
        _ => false,
    }
}

fn is_sqlite_strict_ident(name: &ObjectName) -> bool {
    let parts = object_name_parts(name);
    parts.len() == 1
        && matches!(
            parts[0].as_str(),
            "int" | "integer" | "real" | "text" | "blob" | "any"
        )
}
