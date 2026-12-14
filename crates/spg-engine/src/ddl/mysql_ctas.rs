//! Column definitions for a MySQL table created from a SELECT.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem, SelectStatement};
use spg_sql::mysql_column::MysqlLobSize;
use spg_storage::{ColumnSchema, DataType, MysqlBinary, Row, Value};

use crate::mysql_derived::regexp_shape::{Outcome, Shape};
use crate::{Engine, EngineError, mysql_origins::Ctx};

pub(super) fn columns(
    engine: &Engine,
    select: &SelectStatement,
    columns: &mut [ColumnSchema],
) -> Result<(), EngineError> {
    let ctes: Vec<_> = select.ctes.iter().collect();
    let connection = engine
        .session_param("collation_connection")
        .unwrap_or(crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION);
    let cx = Ctx {
        cat: engine.active_catalog(),
        db: engine.session_param("spg.database").unwrap_or("spg"),
        dialect: engine.sql_dialect(),
        ctes: &ctes,
        connection,
    };
    if !select.unions.is_empty() {
        crate::mysql_union::fill(columns, select, &cx);
        for column in columns {
            column.default = implicit_default(column)?;
        }
        return Ok(());
    }
    let scope = crate::mysql_derived::source_columns(select, &cx);
    let source = |name: &spg_sql::ast::ColumnName| crate::describe::columns::column(&scope, name);
    // a `*` left unexpanded would put the items out of step with the columns
    let in_step = select.items.len() == columns.len();
    for (column, item) in columns.iter_mut().zip(&select.items) {
        let SelectItem::Expr { expr, .. } = item else {
            continue;
        };
        if let Expr::Column(name) = expr
            && let Some(original) = source(name)
        {
            if in_step
                && let Some((e, inner)) = crate::mysql_derived::computed(name, select, &cx, 0)
                && regexp_column(&e, &inner, &cx, true, column)
            {
                continue;
            }
            let nullable = !crate::mysql_not_null::column_not_null(name, select, &cx, 0);
            copied(column, original, nullable);
        } else {
            if in_step && regexp_column(expr, select, &cx, false, column) {
                continue;
            }
            crate::mysql_derived::computed_column(expr, select, &cx, column);
            if crate::mysql_number_reads::bytes::is_literal(expr) {
                column.nullable = false;
            }
            if int_literal(expr) || int_coalesce(expr, &source) {
                column.ty = DataType::Int;
                column.mysql_int_width = None;
                column.is_unsigned = false;
            }
            if let Some(shape) = string_shape(expr, &source, connection) {
                string_column(column, shape, connection);
            }
            column.default = implicit_default(column)?;
        }
    }
    Ok(())
}

fn int_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::Literal(Literal::Integer(value)) if i32::try_from(*value).is_ok())
}

fn int_coalesce<'a>(
    expr: &Expr,
    source: &impl Fn(&spg_sql::ast::ColumnName) -> Option<&'a ColumnSchema>,
) -> bool {
    let Expr::FunctionCall { name, args, .. } = expr else {
        return false;
    };
    // COALESCE aggregates its argument field types when used to create a table.
    name.eq_ignore_ascii_case("coalesce")
        && args.iter().any(int_literal)
        && args.iter().all(|arg| match arg {
            Expr::Column(name) => source(name).is_some_and(|c| {
                !c.is_unsigned && matches!(c.ty, DataType::SmallInt | DataType::Int)
            }),
            Expr::Literal(Literal::Null) => true,
            arg => int_literal(arg),
        })
}

fn copied(column: &mut ColumnSchema, source: &ColumnSchema, nullable: bool) {
    let name = core::mem::take(&mut column.name);
    *column = ColumnSchema::new(name, source.ty, nullable);
    column.default.clone_from(&source.default);
    column.default_text.clone_from(&source.default_text);
    column.runtime_default.clone_from(&source.runtime_default);
    column
        .on_update_runtime
        .clone_from(&source.on_update_runtime);
    column.collation_name.clone_from(&source.collation_name);
    column.collation = source.collation;
    column.is_unsigned = source.is_unsigned;
    column
        .inline_enum_variants
        .clone_from(&source.inline_enum_variants);
    column
        .inline_set_variants
        .clone_from(&source.inline_set_variants);
    column.mysql_int_width = source.mysql_int_width;
    column.mysql_len = source.mysql_len;
    column.mysql_binary = source.mysql_binary;
    column.mysql_fsp = source.mysql_fsp;
    column.mysql_declared_timestamp = source.mysql_declared_timestamp;
    column.mysql_float_md = source.mysql_float_md;
    column.mysql.clone_from(&source.mysql);
    if let Some(decl) = &mut column.mysql {
        decl.is_virtual = false;
        decl.invisible = false;
        decl.own_charset = false;
    }
    if source.auto_increment {
        column.default = Some(match source.ty {
            DataType::SmallInt => Value::SmallInt(0),
            DataType::BigInt => Value::BigInt(0),
            DataType::Numeric { .. } => Value::numeric(0, 0),
            _ => Value::Int(0),
        });
    }
}

#[derive(Clone, Copy)]
struct StringShape<'a> {
    width: u32,
    binary: bool,
    collation: Option<&'a str>,
}

impl StringShape<'_> {
    fn max_bytes(self, connection: &str) -> Option<u32> {
        if self.binary {
            Some(self.width)
        } else {
            let charset = crate::mysql_decl::charset_of(self.collation.unwrap_or(connection));
            self.width
                .checked_mul(crate::mysql_decl::char_bytes(charset))
        }
    }

    fn literal(width: u32, binary: bool) -> Self {
        Self {
            width,
            binary,
            collation: None,
        }
    }
}

fn string_shape<'a>(
    expr: &Expr,
    source: &impl Fn(&spg_sql::ast::ColumnName) -> Option<&'a ColumnSchema>,
    connection: &str,
) -> Option<StringShape<'a>> {
    let shape = |e: &Expr| string_shape(e, source, connection);
    match expr {
        Expr::Column(name) => {
            let column = source(name)?;
            match column.ty {
                DataType::Varchar(width) | DataType::Char(width) => Some(StringShape {
                    width,
                    binary: false,
                    collation: column.collation_name.as_deref(),
                }),
                DataType::Bytes => Some(StringShape::literal(column.mysql_binary?.len, true)),
                _ => None,
            }
        }
        Expr::Literal(Literal::String(text)) => Some(StringShape::literal(
            u32::try_from(text.chars().count()).ok()?,
            false,
        )),
        Expr::Literal(Literal::Null) => Some(StringShape::literal(0, true)),
        Expr::Cast {
            expr,
            target: CastTarget::Named(target),
        } => cast_shape(target, expr, shape, connection),
        Expr::FunctionCall { name, args, .. } => function_shape(name, args, shape, connection),
        _ => None,
    }
}

fn cast_shape<'a>(
    target: &str,
    expr: &Expr,
    shape: impl Fn(&Expr) -> Option<StringShape<'a>>,
    connection: &str,
) -> Option<StringShape<'a>> {
    let width = match (target, expr) {
        ("bytea", Expr::Literal(Literal::String(text))) => {
            u32::try_from(text.strip_prefix("\\x")?.len() / 2).ok()?
        }
        ("binary", _) => shape(expr)?.max_bytes(connection)?,
        _ => target
            .strip_prefix("binary(")?
            .strip_suffix(')')?
            .parse()
            .ok()?,
    };
    Some(StringShape::literal(width, true))
}

fn function_shape<'a>(
    name: &str,
    args: &[Expr],
    shape: impl Fn(&Expr) -> Option<StringShape<'a>>,
    connection: &str,
) -> Option<StringShape<'a>> {
    match (name.to_ascii_lowercase().as_str(), args) {
        ("concat", [first, rest @ ..]) => {
            let mut result = shape(first)?;
            for arg in rest {
                let next = shape(arg)?;
                let binary = result.binary || next.binary;
                result.width = if binary {
                    result
                        .max_bytes(connection)?
                        .checked_add(next.max_bytes(connection)?)?
                } else {
                    result.width.checked_add(next.width)?
                };
                result.binary = binary;
                result.collation = result.collation.or(next.collation);
            }
            Some(result)
        }
        ("upper" | "lower" | "ucase" | "lcase", [arg]) => shape(arg),
        ("unhex", [arg]) => {
            let width = shape(arg)?.max_bytes(connection)?.div_ceil(2);
            Some(StringShape::literal(width, true))
        }
        ("repeat", [arg, Expr::Literal(Literal::Integer(times))]) => {
            let mut result = shape(arg)?;
            result.width = result
                .width
                .checked_mul(u32::try_from((*times).max(0)).ok()?)?;
            Some(result)
        }
        _ => None,
    }
}

fn string_column(column: &mut ColumnSchema, shape: StringShape<'_>, connection: &str) {
    if shape.binary {
        column.ty = DataType::Bytes;
        column.mysql_binary = Some(MysqlBinary {
            len: shape.width,
            fixed: false,
        });
    } else {
        column.ty = DataType::Varchar(shape.width);
        let collation = shape.collation.unwrap_or(connection);
        column.collation_name = Some(collation.into());
        column.collation = if crate::collate::folds_case(collation) {
            spg_storage::Collation::CaseInsensitive
        } else {
            spg_storage::Collation::Binary
        };
    }
    if shape.width == 0 {
        column.mysql.get_or_insert_default().empty = true;
    }
}

/// A column a regexp_substr or regexp_replace result makes.
struct Made {
    ty: DataType,
    binary: Option<MysqlBinary>,
    size: Option<MysqlLobSize>,
    collation: Option<String>,
    not_null: bool,
}

/// Gives `column` the type MySQL makes for `expr`, a regexp_substr or
/// regexp_replace call computed in `select`; `derived` when it is read by
/// name through a derived table, a WITH query or a view. `false`, and the
/// column as it was, for any other expression and a shape not known.
fn regexp_column(
    expr: &Expr,
    select: &SelectStatement,
    cx: &Ctx<'_>,
    derived: bool,
    column: &mut ColumnSchema,
) -> bool {
    let Expr::FunctionCall { name, args, .. } = expr else {
        return false;
    };
    let shape = |s: &Shape<'_>| made(s, derived);
    let Some(made) = crate::mysql_derived::regexp_shape::of_item(name, args, select, cx, shape)
    else {
        return false;
    };
    let name = core::mem::take(&mut column.name);
    *column = ColumnSchema::new(name, made.ty, !made.not_null);
    column.mysql_binary = made.binary;
    let empty = made.ty == DataType::Varchar(0) || made.binary.is_some_and(|b| b.len == 0);
    if made.size.is_some() || empty {
        let decl = column.mysql.get_or_insert_default();
        (decl.size, decl.empty) = (made.size, empty);
    }
    if let Some(collation) = made.collation {
        column.collation = if crate::collate::folds_case(&collation) {
            spg_storage::Collation::CaseInsensitive
        } else {
            spg_storage::Collation::Binary
        };
        column.collation_name = Some(collation);
    }
    true
}

/// A character result is a VARCHAR up to 512 characters, then a TEXT up to
/// 65535 bytes, then a LONGTEXT, or a MEDIUMTEXT up to 16777215 bytes when
/// `derived`; a binary one a VARBINARY, BLOB or LONGBLOB at the same widths,
/// and between BLOB and LONGBLOB unknown when `derived`. Only a binary
/// regexp_replace of operands that cannot be NULL is NOT NULL.
fn made(shape: &Shape<'_>, derived: bool) -> Option<Made> {
    let wide = |bytes: u32| match bytes {
        0..=65_535 => Some(MysqlLobSize::Plain),
        65_536..=16_777_215 if derived => None,
        _ => Some(MysqlLobSize::Long),
    };
    Some(match shape.outcome {
        Outcome::Char { collation, chars } => {
            let bytes = chars.saturating_mul(crate::mysql_decl::char_bytes(
                crate::mysql_decl::charset_of(collation),
            ));
            let (ty, size) = if chars <= 512 {
                (DataType::Varchar(chars), None)
            } else {
                let size = wide(bytes).unwrap_or(MysqlLobSize::Medium);
                (DataType::Text, Some(size))
            };
            Made {
                ty,
                binary: None,
                size,
                collation: Some(collation.into()),
                not_null: false,
            }
        }
        Outcome::Binary { bytes } => {
            let (binary, size) = if bytes <= 512 {
                let binary = MysqlBinary {
                    len: bytes,
                    fixed: false,
                };
                (Some(binary), None)
            } else {
                (None, Some(wide(bytes)?))
            };
            Made {
                ty: DataType::Bytes,
                binary,
                size,
                collation: None,
                not_null: shape.replace && shape.not_null?,
            }
        }
        Outcome::Mismatch { .. } => return None,
    })
}

fn implicit_default(column: &ColumnSchema) -> Result<Option<Value<'static>>, EngineError> {
    if column.nullable {
        return Ok(None);
    }
    let value = match column.ty {
        DataType::Bytes => Value::bytes(Vec::new()),
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) => Value::text(""),
        ty if crate::eval::is_numeric_type(ty) => Value::Int(0),
        _ => return Ok(None),
    };
    crate::conversions::coerce_value(value, column.ty, &column.name, 0).map(Some)
}

pub(super) fn coerce_rows(
    rows: &mut [Row<'static>],
    columns: &[ColumnSchema],
) -> Result<(), EngineError> {
    for row in rows {
        for (at, (value, column)) in row.values.iter_mut().zip(columns).enumerate() {
            let value_to_store =
                crate::aggregate::mysql_avg::materialize(core::mem::replace(value, Value::Null));
            *value = crate::conversions::coerce_value(value_to_store, column.ty, &column.name, at)?;
        }
    }
    Ok(())
}
