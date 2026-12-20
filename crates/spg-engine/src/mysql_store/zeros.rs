//! A zero date or datetime written to a date column from where it is
//! already stored. Where the statement's `sql_mode` takes none, MySQL 9.7
//! judges it as a written `0000-00-00`: refused under a strict mode, warned
//! of elsewhere. A column given its own value, or left to its default,
//! keeps it.

use spg_sql::ast::{CallSyntax, Expr, InsertStatement, Literal};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use super::{DateErrors, Write, for_column};
use crate::zero_dates::{is_zero, of_target, readable, text_fsp, unwelcome};
use crate::{Engine, EngineError};

fn holds_dates(col: &ColumnSchema) -> bool {
    matches!(
        col.ty,
        DataType::Date | DataType::Timestamp | DataType::Timestamptz
    )
}

/// `v`, read from elsewhere than `col`, as `col` is given it: a zero value
/// the statement's `sql_mode` does not take is its text, which
/// [`for_column`] then judges.
pub(crate) fn given(v: Value<'static>, col: &ColumnSchema) -> Value<'static> {
    if !holds_dates(col) || !unwelcome(&v) {
        return v;
    }
    Value::text(text_fsp(&v, col.mysql_fsp.unwrap_or(0)))
}

/// Whether `to` holds a value of `from` as it is.
pub(crate) fn same_type(from: &ColumnSchema, to: &ColumnSchema) -> bool {
    (from.ty, from.mysql_fsp) == (to.ty, to.mysql_fsp)
}

/// Whether `to` is given `from`'s value without writing it anew: its own,
/// or that of the column of its type it is generated as.
pub(super) fn keeps(from: &ColumnSchema, to: &ColumnSchema) -> bool {
    from.name == to.name || to.generated_stored_expr.is_some() && same_type(from, to)
}

/// The zero dates among `rows`, which a CREATE TABLE … SELECT stores as
/// `columns`, judged; the rows count from 1.
pub(crate) fn judge(
    engine: &Engine,
    rows: &[Row<'static>],
    columns: &[ColumnSchema],
) -> Result<(), EngineError> {
    let mut warnings = alloc::vec::Vec::new();
    for (nth, row) in rows.iter().enumerate() {
        for (v, col) in row.values.iter().zip(columns) {
            if is_zero(v) {
                let mut write = Write {
                    row: nth + 1,
                    bend: !engine.sess().mysql_strict,
                    zone: None,
                    warnings: &mut warnings,
                    date_errors: DateErrors::Deferred,
                };
                for_column(given(v.clone(), col), col, true, &mut write)?;
            }
        }
    }
    crate::mysql_truncation::append_assignment_conditions(&mut warnings);
    Ok(())
}

/// The function a VALUES cell of a date column is wrapped in, which gives
/// [`for_column`] the text of a zero value the `sql_mode` does not take.
const GIVEN: &str = "__spg_mysql_zero_given";

/// What `__spg_mysql_zero_given(v, fsp)` answers: `v`, but a zero value the
/// statement does not take is its text, with `fsp` digits of a second.
pub(crate) fn zero_given(args: &[Value<'_>]) -> Value<'static> {
    let v = args.first().map_or(Value::Null, |v| v.clone().into_owned());
    if !unwelcome(&v) {
        return v;
    }
    let fsp = match args.get(1) {
        Some(Value::Int(n)) => u8::try_from(*n).unwrap_or(0),
        Some(Value::BigInt(n)) => u8::try_from(*n).unwrap_or(0),
        _ => 0,
    };
    Value::text(text_fsp(&v, fsp))
}

/// The cell the user wrote, inside the wrapping a VALUES cell of a date
/// column is given.
pub(crate) fn written_cell(e: &Expr) -> &Expr {
    match e {
        Expr::FunctionCall { name, args, .. } if name == GIVEN && args.len() == 2 => &args[0],
        _ => e,
    }
}

/// The zero value a cell that is the whole zero-date cast of a bare
/// subquery's answer or of a bound parameter reads as.
fn whole_zero(e: &Expr) -> Option<Value<'static>> {
    match e {
        Expr::Cast { expr, target } => match expr.as_ref() {
            Expr::Literal(Literal::String(t)) => of_target(&Value::text(t.clone()), target),
            _ => None,
        },
        _ => None,
    }
}

/// A VALUES cell of the date column `col` as the statement gives it. A
/// literal is judged as written; a DEFAULT other than a constant zero stays
/// the marker the row loop knows; any other cell yields its zero value as
/// the text [`for_column`] judges.
fn judged_cell(cell: &mut Expr, col: &ColumnSchema) {
    let text = |v| Expr::Literal(crate::clock::value_to_literal(given(v, col)));
    if matches!(cell, Expr::Literal(_)) {
        return;
    }
    if crate::dml::is_column_default_marker(cell) {
        let zero = (col.default.as_ref()).filter(|v| col.runtime_default.is_none() && unwelcome(v));
        if let Some(v) = zero {
            *cell = text(v.clone());
        }
        return;
    }
    if let Some(v) = whole_zero(cell) {
        *cell = text(v);
        return;
    }
    let fsp = Expr::Literal(Literal::Integer(i64::from(col.mysql_fsp.unwrap_or(0))));
    let written = core::mem::replace(cell, Expr::Literal(Literal::Null));
    *cell = Expr::FunctionCall {
        name: GIVEN.into(),
        args: alloc::vec![written, fsp],
        syntax: CallSyntax::Written,
    };
}

impl Engine {
    /// The VALUES of `s`, a MySQL session's own statement, with each cell of a
    /// date column given as [`judged_cell`] gives it. A log's own statement
    /// was judged when it ran.
    pub(crate) fn judged_zero_cells(&self, s: &mut InsertStatement) {
        if !self.sess().speaks_mysql || crate::replay_mode::active() || readable() {
            return;
        }
        let cols = self.mysql_written_columns(s);
        if !cols.iter().flatten().any(|c| holds_dates(c)) {
            return;
        }
        for row in &mut s.rows {
            for (cell, col) in row.iter_mut().zip(&cols) {
                if let Some(col) = col.filter(|c| holds_dates(c)) {
                    judged_cell(cell, col);
                }
            }
        }
    }
}
