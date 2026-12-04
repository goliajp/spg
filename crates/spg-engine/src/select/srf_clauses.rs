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
        // a LATERAL subquery reads the items before it
        let before = core::cell::RefCell::new(Vec::new());
        crate::describe::columns::in_scope(stmt, cat, &[], &|t| {
            let cols = typed_columns(t, cat, &ctes, &before.borrow());
            before.borrow_mut().extend(qualified(t, &cols));
            cols
        })
    }
}

/// The columns `t` gives, a derived table's or a WITH query's read over
/// `outer` as well; one the typing rules cannot decide, which describing
/// reports as text, is left out, so no overload is chosen over a guess.
pub(crate) fn typed_columns(
    t: &spg_sql::ast::TableRef,
    cat: &Catalog,
    ctes: &[&spg_sql::ast::Cte],
    outer: &[ColumnSchema],
) -> Vec<ColumnSchema> {
    let typing = crate::describe::Typing::Static;
    let cols = crate::describe::relation_columns(t, cat, typing, ctes, 0).unwrap_or_default();
    let query = match &t.lateral_subquery {
        Some(q) => Some((&**q, outer)),
        None => (ctes.iter())
            .find(|c| !t.qualified && c.name == t.name)
            .and_then(|c| c.body.as_select())
            .map(|q| (q, &[][..])),
    };
    let Some((q, outer)) = query else {
        return cols;
    };
    let items: Vec<&Expr> = (q.items.iter())
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    if !q.unions.is_empty() || items.len() != q.items.len() || items.len() != cols.len() {
        return cols;
    }
    let scope = crate::describe::columns::in_scope(q, cat, outer, &|t| {
        crate::describe::relation_columns(t, cat, typing, ctes, 0).unwrap_or_default()
    });
    let mut typed = Vec::with_capacity(cols.len());
    for (mut c, e) in cols.into_iter().zip(items) {
        if c.ty == DataType::Text {
            let Some(shape) = crate::describe::describe_output_expr(e, &scope, Some(cat), typing)
            else {
                continue;
            };
            c.ty = shape.ty;
        }
        typed.push(c);
    }
    typed
}

/// `cols` named as `q.c`, `q` the name `t` is read by, then as they are.
pub(crate) fn qualified(t: &spg_sql::ast::TableRef, cols: &[ColumnSchema]) -> Vec<ColumnSchema> {
    let q = (t.alias.as_deref()).unwrap_or(spg_sql::namespace::bare_of(&t.name));
    let copies = cols.iter().map(|c| ColumnSchema {
        name: alloc::format!("{q}.{}", c.name),
        ..c.clone()
    });
    copies.chain(cols.iter().cloned()).collect()
}
