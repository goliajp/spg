//! The clauses of a SELECT that may not call a set-returning function.

use super::*;
use spg_sql::element_position::Element;

impl Engine {
    /// Refuse a set-returning call, a built-in one or a user `RETURNS SETOF`
    /// one, in WHERE or HAVING (matches PG18 behavior): a predicate is one
    /// value per row or group, which a set cannot be. A call inside a
    /// subquery belongs to that subquery's own target list; a user call is
    /// judged by the overload its arguments' types reach.
    pub(super) fn refuse_sets_in_predicates(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), EngineError> {
        for (e, clause, token) in [
            (&stmt.where_, "WHERE", stmt.where_token),
            (&stmt.having, "HAVING", stmt.having_token),
        ] {
            let Some(e) = e.as_ref().filter(|e| self.may_call_set(e)) else {
                continue;
            };
            let Some(name) = self.set_call_in(e, &self.scope_columns(stmt)) else {
                continue;
            };
            let refused = EngineError::Unsupported(alloc::format!(
                "set-returning functions are not allowed in {clause}"
            ));
            // PG's caret is on the call, the first of its name in the clause
            return Err(match token.index() {
                Some(from) => EngineError::Located {
                    at: Element::Word {
                        from,
                        word: name,
                        nth: 0,
                    },
                    inner: alloc::boxed::Box::new(refused),
                },
                None => refused,
            });
        }
        Ok(())
    }

    /// The columns an expression of `stmt` reads: a derived table's, a
    /// CTE's and a view's as well as a table's, each also as `q.c`.
    fn scope_columns<'a>(
        &'a self,
        stmt: &SelectStatement,
    ) -> alloc::borrow::Cow<'a, [ColumnSchema]> {
        let cat = self.active_catalog();
        let ctes: Vec<&spg_sql::ast::Cte> = stmt.ctes.iter().collect();
        crate::describe::columns::in_scope(stmt, cat, &[], &|t| {
            let typing = crate::describe::Typing::Static;
            crate::describe::relation_columns(t, cat, typing, &ctes, 0).unwrap_or_default()
        })
    }
}
