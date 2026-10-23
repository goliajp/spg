//! The calls that write in a subquery that reads nothing from outside
//! itself: a derived table, a CTE, a scalar, EXISTS or IN subquery. They
//! are run, innermost first, as the same calls of a statement are, and the
//! subquery reads their values: PostgreSQL 18.6 runs them when it reads the
//! subquery, so `SELECT count(*) FROM (SELECT lo_unlink(oid) FROM
//! pg_largeobject_metadata) x` unlinks each object.

use spg_sql::ast::{CteBody, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

impl Engine {
    /// Each subquery of `s` that reads nothing from outside itself, with
    /// its calls that write run.
    pub(super) fn resolve_writing_calls_in_subqueries(
        &mut self,
        s: &mut SelectStatement,
    ) -> Result<(), EngineError> {
        if !self.writes_anywhere(s) {
            return Ok(());
        }
        let from = s.from.iter_mut().flat_map(|f| {
            core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
        });
        for t in from {
            if let Some(sub) = t.lateral_subquery.as_deref_mut() {
                self.resolve_uncorrelated(sub)?;
            }
        }
        for cte in &mut s.ctes {
            if let CteBody::Select(sub) = &mut cte.body {
                self.resolve_uncorrelated(sub)?;
            }
        }
        let items = s.items.iter_mut().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        for e in items.chain(s.where_.as_mut()).chain(s.having.as_mut()) {
            e.for_each_subquery_mut(&mut |sub| self.resolve_uncorrelated(sub))?;
        }
        Ok(())
    }

    fn resolve_uncorrelated(&mut self, sub: &mut SelectStatement) -> Result<(), EngineError> {
        // one that names an outer column runs its calls row by row as it
        // reads; a bare outer name the check misses fails as unknown
        if crate::subquery::select_is_correlated(sub) || !self.writes_anywhere(sub) {
            return Ok(());
        }
        self.resolve_select_writing_calls(sub)
    }

    /// `lo_get`, which the evaluation answers wherever it is.
    fn reads_in_place(n: &spg_sql::ast::Expr) -> bool {
        matches!(n, spg_sql::ast::Expr::FunctionCall { name, args, .. }
            if super::large_objects::is_read_in_place(name, args.len()))
    }

    /// Whether `s` or a subquery of it calls a function that writes.
    pub(super) fn writes_anywhere(&self, s: &SelectStatement) -> bool {
        let mut found = false;
        crate::describe::walk_select(s, &mut |n| {
            found |= self.is_writing_call(n) && !Self::reads_in_place(n);
        });
        if found {
            return true;
        }
        let from = s
            .from
            .iter()
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
        let derived = from.filter_map(|t| t.lateral_subquery.as_deref());
        let ctes = s.ctes.iter().filter_map(|c| match &c.body {
            CteBody::Select(sub) => Some(sub),
            _ => None,
        });
        let mut nested = false;
        let items = s.items.iter().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        for e in items.chain(s.where_.as_ref()).chain(s.having.as_ref()) {
            let _ = e.for_each_subquery::<()>(&mut |sub| {
                nested |= self.writes_anywhere(sub);
                Ok(())
            });
        }
        nested || derived.chain(ctes).any(|sub| self.writes_anywhere(sub))
    }
}
