//! A statement without FROM has no row of its own for a subquery in it to
//! correlate with, so a subquery left unresolved there may name something
//! no scope has: running it alone says which.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// The error of the first subquery a FROM-less `stmt` (or union peer)
    /// left for row evaluation: PostgreSQL 18.6 refuses `select (select
    /// nosuch from t)` with 42703 where SPG reported an internal resolver
    /// error. Run as a subquery of another statement, the error is the
    /// correlation its caller reads as before.
    pub(crate) fn refuse_unresolved_subqueries(
        &self,
        stmt: &mut SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        for (_, peer) in &mut stmt.unions {
            self.refuse_unresolved_subqueries(peer, cancel)?;
        }
        if stmt.from.is_some() {
            return Ok(());
        }
        let mut exprs: Vec<&mut Expr> = (stmt.items.iter_mut())
            .filter_map(|i| match i {
                SelectItem::Expr { expr, .. } => Some(expr),
                _ => None,
            })
            .collect();
        exprs.extend(stmt.where_.as_mut());
        exprs.extend(stmt.having.as_mut());
        for e in exprs {
            e.for_each_subquery_mut(&mut |sub| self.exec_select_cancel(sub, cancel).map(drop))?;
        }
        Ok(())
    }
}
