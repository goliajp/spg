//! Whether a derived table may read the FROM items to its left.

use spg_sql::ast::{ColumnName, Expr, SelectStatement};

/// Whether any column `s` names outside its nested subqueries
/// `left(qualifier, name)` may answer to. A name `s` supplies itself only
/// costs a run per left row.
fn may_read(s: &SelectStatement, left: &dyn Fn(Option<&str>, &str) -> bool) -> bool {
    let mut s = s.clone();
    let mut hit = false;
    let _ = super::super::substitute::walk_select_exprs_mut(&mut s, &mut |e| {
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::Column(ColumnName {
                    qualifier, name, ..
                }) = n
                {
                    hit |= left(qualifier.as_deref(), name);
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        Ok(())
    });
    hit
}

/// Whether a derived table runs once for a join rather than once per left
/// row: it names none of `from`'s items or their columns, `outer`, so a
/// volatile call in it (`(select random()) x`) is one value for every row.
/// `select_is_correlated` alone cannot say: it takes a bare name in a
/// FROM-less body for an outer one, but one in a body with a FROM, whose
/// relations a WITH clause or a function may supply, for the body's own.
pub(super) fn runs_once(
    body: &SelectStatement,
    from: &spg_sql::ast::FromClause,
    outer: &[spg_storage::ColumnSchema],
) -> bool {
    let tables: alloc::vec::Vec<&str> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .map(|t| {
            t.alias
                .as_deref()
                .unwrap_or_else(|| spg_sql::namespace::bare_of(&t.name))
        })
        .collect();
    let last = |n: &str| n.rsplit('.').next().unwrap_or(n).to_ascii_lowercase();
    let named = |n: &str| tables.iter().any(|t| t.eq_ignore_ascii_case(&last(n)));
    let left = |q: Option<&str>, n: &str| match q {
        Some(q) => named(q),
        None => outer.iter().any(|c| last(&c.name) == last(n)),
    };
    !crate::subquery::select_is_correlated(body) && !may_read(body, &left)
}
