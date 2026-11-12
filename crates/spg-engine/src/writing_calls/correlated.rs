//! A subquery that reads the row around it and calls a function that
//! writes. PostgreSQL 18.6 runs it for each of those rows, so `SELECT o,
//! (SELECT lo_create(d.o)) FROM d` creates an object for each row of `d`.
//! It runs as a call does, row by row: the row's values stand for its
//! outer references, and its calls then run as an uncorrelated subquery's.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use super::per_row::Rows;
use crate::{Engine, EngineError};

/// Each subquery expression of `e` with the row (`alias`, `names`) read
/// for its references to it, an IN's left side included.
pub(super) fn bind_subqueries(
    e: &mut Expr,
    alias: &str,
    names: &[String],
    values: &[Value<'static>],
    cat: &Catalog,
) {
    if !crate::subquery::expr_has_subquery(e) {
        return;
    }
    let columns: Vec<ColumnSchema> = (names.iter())
        .map(|n| ColumnSchema::new(n.as_str(), DataType::Text, true))
        .collect();
    let ctx = crate::eval::EvalContext::new(&columns, Some(alias));
    let row = Row::new(values.to_vec());
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        if !is_subquery(n) {
            return false;
        }
        // as the one output of a SELECT with no FROM, each name it reads
        // outside its subqueries is the row's
        let expr = core::mem::replace(n, Expr::Literal(spg_sql::ast::Literal::Null));
        let mut wrap = SelectStatement {
            items: alloc::vec![SelectItem::Expr { expr, alias: None }],
            ..SelectStatement::default()
        };
        crate::subquery::substitute_outer_columns(&mut wrap, &row, &ctx, cat);
        if let Some(SelectItem::Expr { expr, .. }) = wrap.items.pop() {
            *n = expr;
        }
        true
    });
}

/// Whether `calls` run on every row before the sort of `s`, its LIMIT
/// then keeping some: PostgreSQL 18.6 runs a subquery of the output before
/// the sort, where it leaves a call for after it.
pub(super) fn run_before_sort(s: &SelectStatement, calls: &[Expr]) -> bool {
    !s.order_by.is_empty() && calls.iter().any(is_subquery)
}

fn is_subquery(n: &Expr) -> bool {
    matches!(
        n,
        Expr::ScalarSubquery(_)
            | Expr::Exists { .. }
            | Expr::InSubquery { .. }
            | Expr::RowInSubquery { .. }
            | Expr::RowCmpSubquery { .. }
    )
}

impl Engine {
    /// Whether `n` is a subquery expression whose subquery calls a
    /// function that writes.
    pub(super) fn is_writing_subquery(&self, n: &Expr) -> bool {
        let mut found = false;
        if is_subquery(n) {
            let _ = n.for_each_subquery::<()>(&mut |sub| {
                found |= self.writes_anywhere(sub);
                Ok(())
            });
        }
        found
    }

    /// `e` with each column of the row `run` reads read as its value, in
    /// its subqueries too.
    pub(super) fn bind_whole_row(
        &self,
        e: &mut Expr,
        run: &Rows<'_>,
        values: &[Value<'static>],
    ) -> Result<(), EngineError> {
        bind_subqueries(e, run.alias, run.outer, values, self.active_catalog());
        super::per_row::bind_row(e, run.alias, run.names, values)
    }

    /// The subquery expression `n`, its row bound, run and read as its
    /// value.
    pub(super) fn writing_subquery_value(&mut self, n: &Expr) -> Result<Expr, EngineError> {
        let mut n = n.clone();
        n.for_each_subquery_mut(&mut |sub| self.resolve_select_writing_calls(sub))?;
        // read back as the subquery's type, which a NULL or a bytea literal
        // would not carry
        let ty = crate::describe::describe_expr_in(&n, &[], Some(self.active_catalog()))
            .and_then(|s| crate::eval::pg_typeof_name_for_datatype(s.ty))
            .filter(|t| *t != "void");
        let value = super::value_expr(self.value_of(n, &[])?)?;
        Ok(match ty {
            Some(t) => Expr::Cast {
                expr: alloc::boxed::Box::new(value),
                target: crate::eval::declared_return_cast_target(t),
            },
            None => value,
        })
    }
}
