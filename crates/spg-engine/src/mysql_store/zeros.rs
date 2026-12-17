//! A zero date or datetime written to a date column from where it is
//! already stored. Where the statement's `sql_mode` takes none, MySQL 9.7
//! judges it as a written `0000-00-00`: refused under a strict mode, warned
//! of elsewhere. A column given its own value, or left to its default,
//! keeps it.

use spg_sql::ast::{Expr, InsertStatement};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use super::{DateErrors, Write, for_column};
use crate::zero_dates::{is_zero, of_target, text_fsp, unwelcome};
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

impl Engine {
    /// The zero dates a subquery or a parameter left in the VALUES of `s`,
    /// as the text [`for_column`] judges. A log's own statement keeps the
    /// ones it holds, which may be defaults written out.
    pub(crate) fn judged_zero_cells(&self, s: &mut InsertStatement) {
        let zero = |e: &Expr| match e {
            Expr::Cast { expr, target } => match expr.as_ref() {
                Expr::Literal(spg_sql::ast::Literal::String(t)) => {
                    of_target(&Value::text(t.clone()), target)
                }
                _ => None,
            },
            _ => None,
        };
        let judged = |e: &Expr| zero(e).is_some_and(|v| unwelcome(&v));
        if !self.sess().speaks_mysql
            || crate::replay_mode::active()
            || !s.rows.iter().flatten().any(judged)
        {
            return;
        }
        let cols = self.mysql_written_columns(s);
        for row in &mut s.rows {
            for (cell, col) in row.iter_mut().zip(&cols) {
                if let Some(v) = zero(cell).filter(|_| holds_dates(col)) {
                    *cell = Expr::Literal(crate::clock::value_to_literal(given(v, col)));
                }
            }
        }
    }
}
