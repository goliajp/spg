//! The clauses of a SELECT that may not call a set-returning function.

use super::*;
use spg_sql::element_position::Element;

impl Engine {
    /// Refuse a set-returning call, a built-in one or a user `RETURNS SETOF`
    /// one, in WHERE or HAVING (matches PG18 behavior): a predicate is one
    /// value per row or group, which a set cannot be. A call inside a
    /// subquery belongs to that subquery's own target list.
    pub(super) fn refuse_sets_in_predicates(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), EngineError> {
        for (e, clause, token) in [
            (&stmt.where_, "WHERE", stmt.where_token),
            (&stmt.having, "HAVING", stmt.having_token),
        ] {
            let Some(e) = e else { continue };
            let mut call = None;
            crate::expr_analysis::rewrite_nodes_mut(&mut e.clone(), &mut |n| {
                if call.is_some() {
                    return true;
                }
                if self.is_srf_node(n)
                    && let Expr::FunctionCall { name, .. } = &*n
                {
                    call = Some(spg_sql::namespace::bare_of(name).to_string());
                }
                call.is_some()
            });
            let Some(name) = call else { continue };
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
}
