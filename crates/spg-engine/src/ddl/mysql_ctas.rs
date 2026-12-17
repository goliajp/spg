//! Column definitions for a MySQL table created from a SELECT.

use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, DataType, MysqlBinary, Row, Value};

use crate::{Engine, EngineError, mysql_origins::Ctx};

mod bare_cast;
mod regexp;
mod through;
pub(crate) mod union;

use regexp::regexp_column;
use through::passed_on;

/// Whether `s` is a CREATE TABLE … SELECT whose columns MySQL's rules make:
/// a MySQL session's. A release before 9.2.0 gave those it logged the types
/// of the rows, and the rows it logged after them may fit no other.
pub(super) fn applies(engine: &Engine, s: &spg_sql::ast::CreateMaterializedViewStatement) -> bool {
    s.as_plain_table && engine.sess().speaks_mysql && !crate::replay_mode::older_release()
}

/// Leaves the columns and rows as the query gave them, all nullable. In a
/// MySQL session an AVG is stored at its scale, and a cast to BINARY, which
/// gives a string typed as bytes here, is the TEXT column a release before
/// 9.2.0 made of it; one made an AVG's column of no scale.
pub(super) fn as_given(made: &mut [ColumnSchema], rows: &mut [Row<'static>], mysql: bool) {
    for (at, column) in made.iter_mut().enumerate() {
        column.nullable = true;
        let any = |is: fn(&Value<'_>) -> bool| mysql && rows.iter().any(|row| is(&row.values[at]));
        if column.ty == DataType::Bytes && any(|v| matches!(v, Value::Text(_))) {
            column.ty = DataType::Text;
        }
        if matches!(column.ty, DataType::Numeric { precision: 0, .. })
            && crate::replay_mode::older_release()
            && any(|v| crate::aggregate::mysql_avg::average_scale(v).is_some())
        {
            column.ty = DataType::Numeric {
                precision: 0,
                scale: 0,
            };
        }
    }
    crate::aggregate::mysql_avg::materialize_rows(rows, mysql);
}

/// Gives the columns and rows `select` made, `bound` being it with its `*`
/// spelled out, the types MySQL's CREATE TABLE … SELECT stores them as.
pub(super) fn shape(
    engine: &Engine,
    select: &SelectStatement,
    bound: &SelectStatement,
    made: &mut [ColumnSchema],
    rows: &mut [Row<'static>],
) -> Result<(), EngineError> {
    if let Some(name) = starred_twice(select, made) {
        let message = super::duplicate_column_message(name, true);
        return Err(EngineError::Unsupported(message));
    }
    columns(engine, bound, made)?;
    bare_cast::whole_seconds(bound, made, rows);
    crate::mysql_store::judge(engine, rows, made)?;
    coerce_rows(rows, made)
}

/// The first column a second `*` repeats in `select` or a derived table in
/// it, which MySQL refuses; over a join USING or NATURAL the rows have it
/// once only.
fn starred_twice<'a>(select: &SelectStatement, made: &'a [ColumnSchema]) -> Option<&'a str> {
    let mut stars = (select.items.iter().enumerate())
        .filter(|(_, item)| matches!(item, SelectItem::Wildcard))
        .map(|(at, _)| at);
    if let (Some(at), Some(_)) = (stars.next(), stars.next())
        && select.from.as_ref().is_some_and(crate::join_using::merges)
    {
        return made.get(at).map(|c| c.name.as_str());
    }
    (crate::mysql_origins::from_items(select).into_iter())
        .filter_map(|t| t.lateral_subquery.as_deref())
        .find_map(|q| starred_twice(q, made))
}

fn columns(
    engine: &Engine,
    select: &SelectStatement,
    columns: &mut [ColumnSchema],
) -> Result<(), EngineError> {
    let placed_in = crate::mysql_derived::with_queries::read_in_place(select);
    let select = placed_in.as_ref().unwrap_or(select);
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
    for (at, expr) in placed(&select.items, columns.len()) {
        item(expr, select, &scope, &cx, false, &mut columns[at])?;
    }
    Ok(())
}

/// Gives `column` the definition MySQL makes for `expr`, an item of `select`.
/// `scope` and `derived` are as [`computed`] takes them.
fn item(
    expr: &Expr,
    select: &SelectStatement,
    scope: &[ColumnSchema],
    cx: &Ctx<'_>,
    derived: bool,
    column: &mut ColumnSchema,
) -> Result<(), EngineError> {
    if let Expr::Column(name) = expr {
        if passed_on(name, select, cx, column)? {
            return Ok(());
        }
        if let Some(original) = crate::describe::columns::column(scope, name) {
            let nullable = !crate::mysql_not_null::column_not_null(name, select, cx, 0);
            copied(column, original, nullable);
            return Ok(());
        }
    }
    computed(expr, select, scope, cx, derived, column)
}

/// Each written item with the place of the column it makes, of `columns`.
/// A `*` left unexpanded makes the columns the items before and after it
/// leave; an item between two has no known place, and none has where the
/// rows are not as wide as the items say.
fn placed(items: &[SelectItem], columns: usize) -> Vec<(usize, &Expr)> {
    let star = |i: &SelectItem| !matches!(i, SelectItem::Expr { .. });
    let first = items.iter().position(star).unwrap_or(items.len());
    let last = items.iter().rposition(star).unwrap_or(items.len());
    let written = items.iter().filter(|i| !star(i)).count();
    if columns < written || first == items.len() && columns != written {
        return Vec::new();
    }
    (items.iter().enumerate())
        .filter_map(|(i, item)| match item {
            SelectItem::Expr { expr, .. } if i < first => Some((i, expr)),
            SelectItem::Expr { expr, .. } if i > last => Some((columns - (items.len() - i), expr)),
            _ => None,
        })
        .collect()
}

/// Gives `column` the definition MySQL makes for `expr`, computed in
/// `select`, whose FROM columns `scope` describes; `derived` when it is read
/// through a derived table or a view.
fn computed(
    expr: &Expr,
    select: &SelectStatement,
    scope: &[ColumnSchema],
    cx: &Ctx<'_>,
    derived: bool,
    column: &mut ColumnSchema,
) -> Result<(), EngineError> {
    if regexp_column(expr, select, cx, derived, column) {
        return Ok(());
    }
    let source = |name: &spg_sql::ast::ColumnName| {
        through::stored(name, select, cx).or_else(|| crate::describe::columns::column(scope, name))
    };
    crate::mysql_derived::computed_column(expr, select, cx, column);
    if crate::mysql_number_reads::bytes::is_literal(expr) {
        column.nullable = false;
    }
    if int_literal(expr) || int_coalesce(expr, &source) {
        column.ty = DataType::Int;
        column.mysql_int_width = None;
        column.is_unsigned = false;
    }
    if let Some(shape) = string_shape(expr, &source, cx.connection) {
        string_column(column, shape, cx.connection);
    }
    column.default = implicit_default(column)?;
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

fn implicit_default(column: &ColumnSchema) -> Result<Option<Value<'static>>, EngineError> {
    if column.nullable {
        return Ok(None);
    }
    if let Some(first) = column.inline_enum_variants.iter().flatten().next() {
        return Ok(Some(Value::text(first.clone())));
    }
    let value = match column.ty {
        DataType::Bytes => {
            let fixed = column.mysql_binary.filter(|b| b.fixed);
            Value::bytes(alloc::vec![0; fixed.map_or(0, |b| b.len as usize)])
        }
        DataType::Time => Value::Time(0),
        DataType::Bool => Value::Bool(false),
        DataType::Year => Value::Year(0),
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) => Value::text(""),
        ty if crate::eval::is_numeric_type(ty) => Value::Int(0),
        _ => return Ok(None),
    };
    crate::conversions::coerce_value(value, column.ty, &column.name, 0).map(Some)
}

fn coerce_rows(rows: &mut [Row<'static>], columns: &[ColumnSchema]) -> Result<(), EngineError> {
    for row in rows {
        for (at, (value, column)) in row.values.iter_mut().zip(columns).enumerate() {
            let value_to_store =
                crate::aggregate::mysql_avg::materialize(core::mem::replace(value, Value::Null));
            *value = crate::conversions::coerce_value(value_to_store, column.ty, &column.name, at)?;
        }
    }
    Ok(())
}
