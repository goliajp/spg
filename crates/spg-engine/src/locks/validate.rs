//! What a locking clause may not be put on.
//!
//! PostgreSQL 18.6 refuses a locking clause over a query whose result rows
//! do not each stand for one row of each table — and it refuses it the same
//! way when the clause reaches the query from outside, over a derived table
//! or a view (`SELECT * FROM (SELECT count(*) FROM t) s FOR UPDATE`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{LockingClause, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

impl Engine {
    /// The checks for `stmt`'s own locking clause.
    pub(crate) fn validate_locking_clause(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), EngineError> {
        if let Some(lock) = stmt
            .unions
            .iter()
            .find_map(|(_, arm)| arm.locking.as_deref())
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "{} is not allowed with UNION/INTERSECT/EXCEPT",
                super::lock_verb(lock.strength)
            )));
        }
        let Some(lock) = &stmt.locking else {
            return Ok(());
        };
        self.validate_lock_over(stmt, lock)?;
        let verb = super::lock_verb(lock.strength);
        // `FOR UPDATE OF t` must name a relation that is actually in FROM.
        for want in &lock.of_tables {
            if !locking_from_names(stmt)
                .iter()
                .any(|n| n.eq_ignore_ascii_case(want))
            {
                return Err(EngineError::Unsupported(alloc::format!(
                    "relation \"{want}\" in {verb} clause not found in FROM clause"
                )));
            }
        }
        Ok(())
    }

    /// The checks for `lock` applied to `stmt`, whether it is `stmt`'s own
    /// clause or one that reaches it from an enclosing query.
    pub(crate) fn validate_lock_over(
        &self,
        stmt: &SelectStatement,
        lock: &LockingClause,
    ) -> Result<(), EngineError> {
        let verb = super::lock_verb(lock.strength);
        let refuse = |what: &str| {
            Err(EngineError::Unsupported(alloc::format!(
                "{verb} is not allowed with {what}"
            )))
        };
        if !stmt.unions.is_empty() {
            return refuse("UNION/INTERSECT/EXCEPT");
        }
        if stmt.distinct || !stmt.distinct_on.is_empty() {
            return refuse("DISTINCT clause");
        }
        if stmt.group_by.is_some() || stmt.group_by_all {
            return refuse("GROUP BY clause");
        }
        let exprs = || {
            stmt.items.iter().filter_map(|it| match it {
                SelectItem::Expr { expr, .. } => Some(expr),
                _ => None,
            })
        };
        if exprs().any(crate::aggregate::contains_aggregate) {
            return refuse("aggregate functions");
        }
        if exprs().any(crate::window::expr_has_window_pub) {
            return refuse("window functions");
        }
        let lifted = stmt
            .from
            .as_ref()
            .is_some_and(|f| f.primary.from_target_list);
        if lifted || exprs().any(|e| self.expr_contains_srf(e)) {
            return refuse("set-returning functions in the target list");
        }
        Ok(())
    }
}

/// Every relation name (or alias) the FROM clause exposes.
fn locking_from_names(stmt: &SelectStatement) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(f) = &stmt.from {
        let mut push = |t: &spg_sql::ast::TableRef| {
            if let Some(a) = &t.alias {
                out.push(a.clone());
            }
            out.push(t.name.clone());
        };
        push(&f.primary);
        for j in &f.joins {
            push(&j.table);
        }
    }
    out
}
