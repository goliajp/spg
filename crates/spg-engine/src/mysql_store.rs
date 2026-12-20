//! A value written to a column of another type in a MySQL session, as
//! MySQL 9.7 converts it: a number, date or truth value is its text in a
//! string column and its digits in a numeric one (`DATE '2020-01-02'` is
//! 20200102), a number is a date's digits in a DATE or DATETIME column and
//! a member's place in an ENUM or SET one. PostgreSQL assigns none of
//! these, and they were refused here in its words.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, InsertStatement};
use spg_storage::{ColumnSchema, DataType, MysqlMembers, Value};

use crate::EngineError;
use crate::eval::mysql_operands::{mysql_bytes_as_number, temporal_number};
use crate::eval::{SessionCoercion, is_numeric_type, value_to_text as shown};

mod lengths;
mod members;
mod numbers;
mod temporal;
mod zeros;

pub(crate) use temporal::constant_year;
pub(crate) use zeros::{given, judge, same_type, written_cell, zero_given};

#[derive(Clone, Copy)]
pub(crate) enum DateErrors {
    Deferred,
    Ordered,
}

/// The row a value is for, and whether what does not fit is bent with a
/// warning (a non-strict session, `IGNORE`) or refused.
pub(crate) struct Write<'a> {
    pub(crate) row: usize,
    pub(crate) bend: bool,
    /// The session's zone, whose date a time of day is on.
    pub(crate) zone: Option<&'a SessionCoercion>,
    pub(crate) warnings: &'a mut Vec<crate::MysqlWarning>,
    pub(crate) date_errors: DateErrors,
}

impl Write<'_> {
    /// `message` as the statement's error, or as a warning beside `bent`.
    fn bent(
        &mut self,
        code: u16,
        message: String,
        bent: Value<'static>,
    ) -> Result<Value<'static>, EngineError> {
        if !self.bend {
            return Err(EngineError::Unsupported(message));
        }
        self.warnings.push(crate::MysqlWarning {
            level: "Warning",
            code,
            message,
        });
        Ok(bent)
    }

    fn truncated(
        &mut self,
        col: &ColumnSchema,
        bent: Value<'static>,
    ) -> Result<Value<'static>, EngineError> {
        let (name, row) = (&col.name, self.row);
        let message = alloc::format!("Data truncated for column '{name}' at row {row}");
        self.bent(1265, message, bent)
    }

    fn out_of_range(
        &mut self,
        col: &ColumnSchema,
        bent: Value<'static>,
    ) -> Result<Value<'static>, EngineError> {
        let (name, row) = (&col.name, self.row);
        let message = alloc::format!("Out of range value for column '{name}' at row {row}");
        self.bent(1264, message, bent)
    }
}

/// `v` as `col` takes it, where MySQL converts it; else `v`, which the
/// column's own rules then judge.
pub(crate) fn for_column(
    v: Value<'static>,
    col: &ColumnSchema,
    mysql: bool,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    if !mysql || v.is_null() {
        return Ok(v);
    }
    let v = carried(v, col);
    if let Some(all) = &col.inline_enum_variants {
        return members::one(v, all, col, w);
    }
    if let Some(all) = &col.inline_set_variants {
        return members::set(v, all, col, w);
    }
    match col.ty {
        DataType::Year => temporal::year(&v, col, w),
        DataType::Date | DataType::Timestamp | DataType::Timestamptz => temporal::date(v, col, w),
        DataType::Time => {
            let bend = (true, w.bend);
            crate::mysql_time::for_column(v, col, w.row, bend, w.warnings)
        }
        t if is_numeric_type(t) => numbers::number(v, col, w),
        _ => lengths::held(v, col, w),
    }
}

/// `v` as `col`'s kind of type holds it, whether or not it then fits.
fn carried(v: Value<'static>, col: &ColumnSchema) -> Value<'static> {
    let v = crate::aggregate::mysql_avg::exact_value(v);
    match col.ty {
        _ if col.inline_enum_variants.is_some() || col.inline_set_variants.is_some() => match v {
            Value::Bytes(_)
            | Value::Date(_)
            | Value::Timestamp(_)
            | Value::Time(_)
            | Value::ZeroDate
            | Value::ZeroTimestamp => text(v),
            v => v,
        },
        // a TEXT or BLOB column takes a FLOAT's own digits, a shorter one its DOUBLE's
        DataType::Text if matches!(v, Value::Real(_)) => Value::text(shown(&v)),
        DataType::Bytes if matches!(v, Value::Real(_)) && col.mysql_binary.is_none() => {
            bytes(Value::text(shown(&v)))
        }
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) => text(v),
        DataType::Bytes => bytes(v),
        t if is_numeric_type(t) => number(v),
        DataType::Year
            if matches!(v, Value::Timestamp(_) | Value::Time(_))
                || crate::zero_dates::is_zero(&v) =>
        {
            temporal_number(v)
        }
        DataType::Date | DataType::Timestamp | DataType::Timestamptz | DataType::Time => match v {
            Value::Date(_) | Value::ZeroDate | Value::ZeroTimestamp if col.ty == DataType::Time => {
                Value::Time(0)
            }
            // FALSE is the number 0, a zero date
            Value::Bool(_) if col.ty != DataType::Time => number(v),
            Value::Year(_) | Value::Bool(_) | Value::Bytes(_) | Value::Json(_) => text(v),
            v => v,
        },
        _ => v,
    }
}

/// `v` as a string column holds it; bytes that are no characters stay bytes.
fn text(v: Value<'static>) -> Value<'static> {
    match &v {
        Value::Text(_) | Value::BpChar(_) => v,
        Value::Json(s) => Value::text(s.to_string()),
        Value::Bytes(b) => match core::str::from_utf8(b) {
            Ok(s) => Value::text(String::from(s)),
            Err(_) => v,
        },
        Value::Bool(b) => Value::text(if *b { "1" } else { "0" }),
        Value::Year(y) => Value::text(y.to_string()),
        Value::ZeroDate | Value::ZeroTimestamp => Value::text(crate::zero_dates::text_fsp(&v, 0)),
        // a FLOAT is written as the DOUBLE it is
        Value::Real(x) => text(Value::Float(f64::from(*x))),
        _ => crate::eval::cast::cast_value_ref_in(v.clone(), &CastTarget::Text, true).unwrap_or(v),
    }
}

/// `v` as a BLOB or binary column holds it.
fn bytes(v: Value<'static>) -> Value<'static> {
    match text(v) {
        Value::Text(s) => Value::bytes(s.into_owned().into_bytes()),
        v => v,
    }
}

fn number(v: Value<'static>) -> Value<'static> {
    match v {
        Value::Bool(b) => Value::BigInt(i64::from(b)),
        Value::Year(y) => Value::BigInt(i64::from(y)),
        // a binary string, the number its bytes are: `0x10` is 16
        Value::Bytes(b) => mysql_bytes_as_number(&b),
        Value::Json(s) => Value::Text(s),
        v => temporal_number(v),
    }
}

impl crate::Engine {
    /// The columns an INSERT writes, in the order its rows give them: through
    /// a view, its base table's. `None` for a name none is, or a view's
    /// computed column.
    fn mysql_written_columns(&self, s: &InsertStatement) -> Vec<Option<&ColumnSchema>> {
        let cat = self.active_catalog();
        if let Some(t) = cat.get_written(&s.table, s.table_qualified) {
            let cols = t.schema().columns.as_slice();
            return match &s.columns {
                None => cols.iter().map(Some).collect(),
                Some(names) => (names.iter())
                    .map(|n| cols.iter().find(|c| c.name.eq_ignore_ascii_case(n)))
                    .collect(),
            };
        }
        let Some((base, names)) = self.view_written_columns(&s.table, s.columns.as_deref()) else {
            return Vec::new();
        };
        let cols = cat
            .get(&base)
            .map_or(&[][..], |t| t.schema().columns.as_slice());
        let base_col = |n: &String| cols.iter().find(|c| c.name == *n);
        names
            .iter()
            .map(|n| n.as_ref().and_then(base_col))
            .collect()
    }

    /// The columns a MySQL session's `INSERT … SELECT` writes, in the order
    /// its SELECT gives them, and the members of the ENUM or SET column each
    /// is read from; none in a PostgreSQL session.
    pub(crate) fn mysql_insert_targets(
        &self,
        s: &InsertStatement,
    ) -> Vec<(ColumnSchema, Option<MysqlMembers>)> {
        let Some(q) = (s.select_source.as_deref()).filter(|_| self.sess().speaks_mysql) else {
            return Vec::new();
        };
        let cat = self.active_catalog();
        let written = self.mysql_written_columns(s);
        let ctes: Vec<&spg_sql::ast::Cte> = q.ctes.iter().collect();
        let cx = crate::mysql_origins::Ctx {
            cat,
            db: self.session_param("spg.database").unwrap_or("spg"),
            dialect: self.sql_dialect(),
            ctes: &ctes,
            connection: (self.session_param("collation_connection"))
                .unwrap_or(crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION),
        };
        let read = crate::mysql_origins::of_select(q, &cx, 0).unwrap_or_default();
        let mut members = read.into_iter().map(|(_, o)| o.and_then(|o| o.members));
        (written.into_iter().flatten())
            .map(|c| (c.clone(), members.next().flatten()))
            .collect()
    }
}

/// `v`, which `e` answered over `cols`, as `col` reads it: an ENUM or SET
/// column is its number to a numeric column, and a binary string its
/// characters, where a literal `0x10` is the number 16.
pub(crate) fn read(
    v: Value<'static>,
    e: &Expr,
    cols: &[ColumnSchema],
    col: &ColumnSchema,
) -> Value<'static> {
    if crate::mysql_number_reads::bytes::is_literal(e) {
        return v;
    }
    let from = match e {
        Expr::Column(c) => crate::describe::columns::column(cols, c),
        _ => None,
    };
    if crate::zero_dates::is_zero(&v) && from.is_some_and(|c| zeros::keeps(c, col)) {
        return v;
    }
    from_string(v, from.and_then(|c| c.mysql_members()).as_ref(), col)
}

pub(crate) fn from_string(
    v: Value<'static>,
    from: Option<&MysqlMembers>,
    col: &ColumnSchema,
) -> Value<'static> {
    if !is_numeric_type(col.ty) && col.ty != DataType::Year {
        return given(v, col);
    }
    from.and_then(|m| members::place(&v, m)).unwrap_or(match v {
        Value::Bytes(_) => text(v),
        v => v,
    })
}

/// `v`, as `INSERT … SELECT` reads it from a column of members `from` and
/// gives it to `col`, as the expression that writes it.
pub(crate) fn selected(
    v: Value<'static>,
    from: Option<&MysqlMembers>,
    col: &ColumnSchema,
) -> Result<Expr, EngineError> {
    let v = match carried(from_string(v, from, col), col) {
        Value::Year(y) => Value::Int(i32::from(y)),
        v => v,
    };
    let bytes = matches!(v, Value::Bytes(_));
    let e = crate::substitute::value_to_literal_expr_permissive(v)?;
    Ok(if bytes {
        Expr::Cast {
            expr: Box::new(e),
            target: CastTarget::Bytea,
        }
    } else {
        e
    })
}
