//! Where a correlated locking subquery sits, and the rows it runs for.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

/// The correlated locking subqueries of `sel` itself (its select list,
/// WHERE, HAVING, ORDER BY and join conditions), taken out with their
/// clauses cleared, each group with the rows its position runs it for.
pub(super) fn placements(
    sel: &mut SelectStatement,
) -> Vec<(SelectStatement, Vec<SelectStatement>)> {
    let mut in_items = Vec::new();
    for item in &mut sel.items {
        if let SelectItem::Expr { expr, .. } = item {
            in_items.extend(take_locking_correlated(expr));
        }
    }
    let (in_where, where_others) = split_where(sel.where_.as_mut());
    let (in_having, having_others) = split_where(sel.having.as_mut());
    let mut in_order = Vec::new();
    for o in &mut sel.order_by {
        in_order.extend(take_locking_correlated(&mut o.expr));
    }
    let mut in_on = Vec::new();
    if let Some(f) = sel.from.as_mut() {
        for (i, j) in f.joins.iter_mut().enumerate() {
            let (subs, others) = split_where(j.on.as_mut());
            if !subs.is_empty() {
                in_on.push((i, subs, others));
            }
        }
    }
    let mut base = sel.clone();
    base.locking = None;
    base.unions.clear();
    let mut out = Vec::new();
    let mut rows = before_grouping(&base);
    rows.where_ = where_others;
    out.push((rows, in_where));
    let mut groups = base.clone();
    groups.having = having_others;
    clear_ordering(&mut groups);
    out.push((groups, in_having));
    let mut sorted = base.clone();
    clear_ordering(&mut sorted);
    out.push((sorted, in_order));
    for (i, subs, others) in in_on {
        let mut pairs = before_grouping(&base);
        if let Some(f) = pairs.from.as_mut() {
            f.joins[i].on =
                Some(others.unwrap_or(Expr::Literal(spg_sql::ast::Literal::Bool(true))));
        }
        out.push((pairs, subs));
    }
    out.push((base, in_items));
    out.retain(|(_, subs)| !subs.is_empty());
    out
}

/// `cond`, written over the derived table `name`, in terms of `inner`'s
/// own FROM — `None` when a column does not map to one of its outputs or
/// PostgreSQL would not push into it.
pub(super) fn inside(inner: &SelectStatement, cond: &Expr, name: &str) -> Option<Expr> {
    if inner.limit.is_some()
        || inner.offset.is_some()
        || inner.distinct
        || !inner.distinct_on.is_empty()
        || inner.group_by.is_some()
        || !inner.unions.is_empty()
    {
        return None;
    }
    let mut out = cond.clone();
    let ok = core::cell::Cell::new(true);
    let _ = out.for_each_node_mut::<()>(
        &mut |n| {
            let Expr::Column(c) = n else {
                return Ok(());
            };
            if !c
                .qualifier
                .as_deref()
                .is_none_or(|q| q.eq_ignore_ascii_case(name))
            {
                return Ok(());
            }
            let named = inner.items.iter().find_map(|i| match i {
                SelectItem::Expr { expr, alias } => {
                    let out = alias
                        .clone()
                        .unwrap_or_else(|| crate::select::default_output_name(expr, false));
                    (out == c.name).then(|| expr.clone())
                }
                _ => None,
            });
            match named {
                Some(e) => *n = e,
                None if inner
                    .items
                    .iter()
                    .any(|i| matches!(i, SelectItem::Wildcard)) =>
                {
                    c.qualifier = None;
                }
                None => ok.set(false),
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    ok.get().then_some(out)
}

/// The conjuncts of `w` that hold a correlated locking subquery (taken
/// out, their clauses cleared in `w`), and the rest.
pub(in crate::locks) fn split_where(w: Option<&mut Expr>) -> (Vec<SelectStatement>, Option<Expr>) {
    let Some(w) = w else {
        return (Vec::new(), None);
    };
    let mut subs = Vec::new();
    let mut others: Option<Expr> = None;
    for c in crate::reorder::split_and_conjunctions(&w.clone()) {
        let mut c = c.clone();
        let found = take_locking_correlated(&mut c);
        if found.is_empty() {
            others = Some(match others {
                None => c,
                Some(o) => crate::locks::nested::and(o, c),
            });
        }
        subs.extend(found);
    }
    take_locking_correlated(w);
    (subs, others)
}

/// The correlated subqueries directly in `e` (not inside another
/// subquery) that lock or hold ones that do, each taken out of `e` with
/// those clauses cleared there.
pub(in crate::locks) fn take_locking_correlated(e: &mut Expr) -> Vec<SelectStatement> {
    let mut found = Vec::new();
    let _ = e.for_each_node_mut::<()>(
        &mut |node| {
            let s = match node {
                Expr::ScalarSubquery(s)
                | Expr::Exists { subquery: s, .. }
                | Expr::InSubquery { subquery: s, .. }
                | Expr::RowInSubquery { subquery: s, .. }
                | Expr::RowCmpSubquery { subquery: s, .. } => s,
                _ => return Ok(()),
            };
            if !crate::subquery::select_is_correlated(s) {
                return Ok(());
            }
            if s.locking.is_some() {
                found.push((**s).clone());
                s.locking = None;
            } else if crate::locks::find::deep_lock(s).is_some() {
                // It only carries locking subqueries: those it holds are
                // run through it, and cleared here as they will be there.
                found.push((**s).clone());
                placements(s);
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

pub(super) fn clear_locking_correlated(sel: &mut SelectStatement) {
    let _ = crate::substitute::walk_select_exprs_mut(sel, &mut |e| {
        take_locking_correlated(e);
        Ok(())
    });
    for (_, arm) in &mut sel.unions {
        clear_locking_correlated(arm);
    }
}

/// The rows of `sel` before GROUP BY, DISTINCT, ORDER BY and LIMIT.
fn before_grouping(sel: &SelectStatement) -> SelectStatement {
    let mut rows = sel.clone();
    rows.group_by = None;
    rows.group_by_all = false;
    rows.having = None;
    rows.distinct = false;
    rows.distinct_on.clear();
    clear_ordering(&mut rows);
    rows
}

fn clear_ordering(sel: &mut SelectStatement) {
    sel.order_by.clear();
    sel.limit = None;
    sel.offset = None;
    sel.limit_with_ties = false;
}

/// ORDER BY items that name an output column by position or alias, spelled
/// out, so the select list can be replaced.
pub(super) fn pin_order_by(sel: &mut SelectStatement) {
    for o in &mut sel.order_by {
        let item = match &o.expr {
            Expr::Literal(spg_sql::ast::Literal::Integer(n)) => usize::try_from(*n)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| sel.items.get(i)),
            Expr::Column(c) if c.qualifier.is_none() => sel
                .items
                .iter()
                .find(|i| matches!(i, SelectItem::Expr { alias: Some(a), .. } if *a == c.name)),
            _ => None,
        };
        if let Some(SelectItem::Expr { expr, .. }) = item {
            o.expr = expr.clone();
        }
    }
}
