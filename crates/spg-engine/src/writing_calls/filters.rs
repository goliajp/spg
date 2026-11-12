//! A filter some of whose terms call a function that writes. PostgreSQL
//! 18.6 tests the cheaper terms of an AND first, so a call in one runs only
//! on the rows the others let through: `WHERE lo_unlink(lo) = 1 AND id > 10`
//! unlinks no object of a row `id > 10` turns away. The terms that call
//! none go into the scan; the rest run row by row on what it yields. The
//! one row a FROM-less SELECT makes is there only when its filter holds,
//! so its calls run after the filter, and none when it fails.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, SelectItem};
use spg_storage::Value;

use crate::Engine;

fn terms(e: &Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::Binary {
            lhs,
            op: BinOp::And,
            rhs,
        } => {
            terms(lhs, out);
            terms(rhs, out);
        }
        other => out.push(other.clone()),
    }
}

fn joined(parts: Vec<Expr>) -> Option<Expr> {
    parts.into_iter().reduce(|lhs, rhs| Expr::Binary {
        lhs: Box::new(lhs),
        op: BinOp::And,
        rhs: Box::new(rhs),
    })
}

impl Engine {
    /// Whether `e` calls a function that writes anywhere in it.
    pub(super) fn calls_writing(&self, e: &Expr) -> bool {
        let mut found = false;
        crate::describe::walk_expr(e, &mut |n| found |= self.is_writing_call(n));
        found
    }

    /// `w` as the terms the scan can test and the terms that call a
    /// function that writes, each `None` when there is none.
    pub(super) fn split_filter(&self, w: &Expr) -> (Option<Expr>, Option<Expr>) {
        let mut all = Vec::new();
        terms(w, &mut all);
        let (writing, plain): (Vec<Expr>, Vec<Expr>) =
            all.into_iter().partition(|t| self.calls_writing(t));
        (joined(plain), joined(writing))
    }

    /// The calls of a FROM-less SELECT `s`, run.
    pub(super) fn resolve_from_less(
        &mut self,
        s: &mut spg_sql::ast::SelectStatement,
        ctes: &[spg_sql::ast::Cte],
    ) -> Result<(), crate::EngineError> {
        let mut holds = true;
        if let Some(w) = &mut s.where_ {
            self.resolve_writing_calls_in(w, ctes)?;
            holds = matches!(self.value_of(w.clone(), ctes)?, Value::Bool(true));
        }
        for item in &mut s.items {
            let SelectItem::Expr { expr, alias } = item else {
                continue;
            };
            let named = spg_sql::ast::figure_column_name(expr);
            let mut replaced = false;
            if holds {
                replaced = self.resolve_writing_calls_in(expr, ctes)?;
            } else {
                crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
                    let unrun = self
                        .is_large_object_call(n)
                        .then(|| super::large_objects::unrun(n));
                    let hit = unrun.flatten().map(|e| *n = e).is_some();
                    replaced |= hit;
                    hit
                });
            }
            if replaced && alias.is_none() {
                *alias = named;
            }
        }
        Ok(())
    }
}
