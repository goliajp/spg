//! The new values an UPDATE's SET gives one row. PostgreSQL reads the row as
//! it was in every item; MySQL's single-table UPDATE goes left to right, an
//! item reading what the ones before it gave, and advances an `ON UPDATE
//! CURRENT_TIMESTAMP` column only when the others changed the row.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, Row, Value};

use super::implicit_null::{NullRule, breaks, implicit_value};
use super::source_rows::SourceRows;
use super::{assigned_value, is_column_default_marker, mysql_assign};
use crate::eval::{self, DmlSession, EvalContext, SessionCoercion};
use crate::{
    CancelToken, Engine, EngineError, MysqlWarning, eval_runtime_default_free, expr_has_subquery,
};

/// What a SET list reads and writes, the same for every row.
pub(super) struct SetItems<'a> {
    /// the columns a row is read with, a system column's included
    pub(super) cols: &'a [ColumnSchema],
    pub(super) targets: &'a [(usize, &'a Expr)],
    /// the `ON UPDATE` columns SET leaves alone, and their expressions
    pub(super) auto: &'a [(usize, String)],
    pub(super) now: Option<i64>,
    pub(super) sess: &'a DmlSession,
    /// a MySQL session, and whether it bends what does not fit
    pub(super) mysql: bool,
    pub(super) non_strict: bool,
    /// items read what the ones before them gave
    pub(super) in_order: bool,
    /// the rule for a NULL in a NOT NULL column; none when the checks after decide
    pub(super) nulls: Option<NullRule<'a>>,
    /// BEFORE triggers see such a NULL first
    pub(super) hold_nulls: bool,
}

impl Engine {
    /// The new values of the row at `pos`, the `nth` the statement changes;
    /// `row` may end in system columns, which the table's `arity` leaves out.
    pub(super) fn set_row(
        &self,
        s: &SetItems<'_>,
        (pos, nth, arity): (usize, usize, usize),
        row: &Row<'static>,
        sources: Option<&mut SourceRows>,
        (ctx, cancel): (&EvalContext<'_>, CancelToken<'_>),
        bent: &mut Vec<(usize, MysqlWarning)>,
    ) -> Result<Vec<Value<'static>>, EngineError> {
        let mut new: Vec<Value<'static>> = row.values[..arity].to_vec();
        let mut warnings = Vec::new();
        let (joined_cols, joined_row);
        let mut set_ctx = ctx.clone();
        let source_row = if let Some(src) = sources {
            self.read_source_row(src, pos, row, ctx, cancel)?;
            joined_cols = [s.cols, &src.columns].concat();
            set_ctx.columns = &joined_cols;
            let mut values = row.values.clone();
            values.extend(src.row(pos));
            joined_row = Row::new(values);
            &joined_row
        } else {
            row
        };
        let mut so_far = (s.in_order && s.targets.len() > 1).then(|| source_row.clone());
        for (at, expr) in s.targets {
            let read = so_far.as_ref().unwrap_or(source_row);
            let v = self.set_value(s, (*at, nth), expr, read, (&set_ctx, cancel), &mut warnings)?;
            if let Some(r) = &mut so_far {
                r.values[*at] = v.clone();
            }
            new[*at] = v;
        }
        if !s.auto.is_empty() && (s.nulls.is_none() || changes(s.cols, &row.values, &new)?) {
            for (at, src) in s.auto {
                let ty = s.cols[*at].ty;
                new[*at] = eval_runtime_default_free(src, ty, s.now, Some(s.sess), None)?;
            }
        }
        bent.extend(warnings.into_iter().map(|w| (pos, w)));
        Ok(new)
    }

    fn set_value(
        &self,
        s: &SetItems<'_>,
        (at, nth): (usize, usize),
        expr: &Expr,
        read: &Row<'static>,
        (ctx, cancel): (&EvalContext<'_>, CancelToken<'_>),
        warnings: &mut Vec<MysqlWarning>,
    ) -> Result<Value<'static>, EngineError> {
        let col = &s.cols[at];
        if is_column_default_marker(expr) {
            let v = self.assigned_default(col, s.sess, s.non_strict.then_some(&mut *warnings))?;
            // warned of as 1364, or refused, already
            let unset = s.nulls.is_some() && s.non_strict && breaks(&v, col);
            let implicit = if unset { implicit_value(col)? } else { None };
            return Ok(implicit.unwrap_or(v));
        }
        // a correlated subquery reads the target row as its outer one; any
        // other was computed before the first row
        let v = if expr_has_subquery(expr) {
            self.eval_expr_with_correlated(expr, read, ctx, cancel, None)?
        } else {
            eval::eval_expr(expr, read, ctx)?
        };
        if let Some(rule) = s.nulls.as_ref().filter(|_| breaks(&v, col)) {
            return if s.hold_nulls {
                Ok(v)
            } else {
                rule.store(col, &read.values, warnings)
            };
        }
        let sc = SessionCoercion::from_ctx(ctx);
        let v = assigned_value::read(v, expr, col, ctx, sc.as_ref())?;
        let v = if s.mysql {
            let v = crate::mysql_store::read(v, expr, ctx.columns, col);
            mysql_assign::assign(v, col, nth, s.non_strict, sc.as_ref(), warnings)?
        } else {
            v
        };
        assigned_value::fit(v, expr, (at, col), ctx, sc.as_ref())
    }
}

/// Whether `new` differs from `old`, a NULL still held for the triggers
/// counted as the value it would be stored as.
fn changes(
    cols: &[ColumnSchema],
    old: &[Value<'static>],
    new: &[Value<'static>],
) -> Result<bool, EngineError> {
    for ((col, old), new) in cols.iter().zip(old).zip(new) {
        let held = if breaks(new, col) {
            implicit_value(col)?
        } else {
            None
        };
        if held.as_ref().unwrap_or(new) != old {
            return Ok(true);
        }
    }
    Ok(false)
}
