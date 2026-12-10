//! An aggregate a subquery computes over the grouped outer query's columns
//! alone belongs to that outer query, as in PostgreSQL: `select k, (select
//! sum(v)) from t group by k` sums each group of `t`.

use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, SrcToken};

use super::is_aggregate_name;
use super::ungrouped::Scope;
use crate::from_names::Names;

mod column_reads;
use column_reads::expr_reads;
pub(super) use column_reads::reads_only;
pub(crate) use column_reads::{outside_reads, reads_outside};

/// Whether `e` calls an aggregate of `s`'s own: one reading a column `s`'s
/// FROM supplies, or none (`count(*)`). An aggregate of outer columns alone
/// belongs to the enclosing grouped query, and may stand in `s`'s WHERE.
pub(crate) fn has_own_aggregate(e: &Expr, s: &SelectStatement, names: Names<'_>) -> bool {
    own_aggregate(e, s, names).is_some()
}

/// The first column of `s`'s an aggregate of `s`'s own in `e` reads, `NONE`
/// for one reading none.
fn own_aggregate(e: &Expr, s: &SelectStatement, names: Names<'_>) -> Option<SrcToken> {
    // the scope lists every column of the FROM: built only for an aggregate
    let scope = core::cell::OnceCell::new();
    let mut own = None;
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if !is_aggregate_call(n) {
                return Ok(());
            }
            let scope = scope.get_or_init(|| Scope::of(s, names));
            if !reads_only(n, &|c: &ColumnName| !scope.supplies(c), names) {
                let mut at = SrcToken::NONE;
                let mut see = |c: &ColumnName| {
                    if scope.supplies(c) {
                        at = earlier(Some(at), c.token);
                    }
                };
                expr_reads(n, &mut Vec::new(), names, &mut see);
                own = Some(earlier(own, at));
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    own
}

// the one written first; one of no place goes last
fn earlier(a: Option<SrcToken>, b: SrcToken) -> SrcToken {
    let at = |t: SrcToken| t.index().unwrap_or(usize::MAX);
    match a {
        Some(a) if at(a) <= at(b) => a,
        _ => b,
    }
}

/// PostgreSQL's refusal of an aggregate of `s`'s in its WHERE, or in a
/// subquery of its FROM (`from t, lateral (select sum(t.v)) x`). One a
/// subquery computes is located by a column of `s`'s it reads.
pub(crate) fn refuse_misplaced(
    s: &SelectStatement,
    names: Names<'_>,
) -> Result<(), crate::EngineError> {
    let refused = |clause: &str| {
        crate::EngineError::Unsupported(alloc::format!(
            "aggregate functions are not allowed in {clause}"
        ))
    };
    let at = |token, clause| crate::EngineError::At {
        token,
        inner: alloc::boxed::Box::new(refused(clause)),
    };
    if let Some(w) = &s.where_ {
        // PostgreSQL points at the first one written
        let own = own_aggregate(w, s, names);
        let claimed = claims(subqueries(core::iter::once(w)), s, names);
        if let Some(t) = claimed.map_or(own, |c| Some(earlier(own, c))) {
            return Err(at(t, "WHERE"));
        }
    }
    let mut ons = s
        .from
        .iter()
        .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref()));
    if let Some(t) = ons.find_map(|on| own_aggregate(on, s, names)) {
        return Err(at(t, "JOIN conditions"));
    }
    let from = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
    let bodies = from.filter_map(|t| t.lateral_subquery.as_deref().cloned());
    match claims(bodies.collect(), s, names) {
        Some(t) => Err(at(t, "FROM clause of their own query level")),
        None => Ok(()),
    }
}

/// PostgreSQL's refusal of an aggregate a subquery in `s`'s row count `e`
/// computes over `s`'s columns alone (`limit (select count(t.v) from u)`):
/// it is `s`'s, and `clause` takes none.
pub(crate) fn refuse_in_count(
    e: &Expr,
    s: &SelectStatement,
    names: Names<'_>,
    clause: &str,
) -> Result<(), crate::EngineError> {
    match claims(subqueries(core::iter::once(e)), s, names) {
        Some(token) => Err(crate::EngineError::At {
            token,
            inner: alloc::boxed::Box::new(crate::EngineError::Unsupported(alloc::format!(
                "aggregate functions are not allowed in {clause}"
            ))),
        }),
        None => Ok(()),
    }
}

/// `stmt` with each branch grouped by `()` that has no grouping or aggregate
/// of its own but a subquery computing one over its columns: PostgreSQL then
/// aggregates that branch into one row (`select (select max(t.v)) from t`).
pub(crate) fn grouped_by_subquery(
    stmt: &SelectStatement,
    names: Names<'_>,
) -> Option<SelectStatement> {
    let peers: Vec<_> = stmt
        .unions
        .iter()
        .map(|(_, p)| grouped_by_subquery(p, names))
        .collect();
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    // a union's ORDER BY sorts the whole union
    let keys = stmt.order_by.iter().filter(|_| stmt.unions.is_empty());
    let own = !super::uses_aggregate(stmt)
        && crate::subquery::expr_tree_has_subquery(stmt)
        && claims(subqueries(items.chain(keys.map(|o| &o.expr))), stmt, names).is_some();
    if !own && peers.iter().all(Option::is_none) {
        return None;
    }
    let mut s = stmt.clone();
    if own {
        s.group_by = Some(Vec::new());
    }
    for ((_, peer), grouped) in s.unions.iter_mut().zip(peers) {
        if let Some(g) = grouped {
            *peer = g;
        }
    }
    Some(s)
}

/// A column of `stmt`'s FROM that an aggregate in `subs` reads with only
/// columns from outside its subquery: such an aggregate is `stmt`'s (with
/// none of `stmt`'s, it is a query further out's).
fn claims(
    subs: Vec<SelectStatement>,
    stmt: &SelectStatement,
    names: Names<'_>,
) -> Option<SrcToken> {
    if subs.is_empty() {
        return None;
    }
    let home = core::cell::OnceCell::new();
    let found = core::cell::Cell::new(None);
    let place: &mut dyn FnMut(&Expr) -> Expr = &mut |call: &Expr| {
        let home = home.get_or_init(|| Scope::of(stmt, names));
        let mut see = |c: &ColumnName| {
            if home.supplies(c) {
                found.set(Some(earlier(found.get(), c.token)));
            }
        };
        expr_reads(call, &mut Vec::new(), names, &mut see);
        call.clone()
    };
    let scopes = core::cell::RefCell::new(Vec::new());
    let place = core::cell::RefCell::new(place);
    let lifted = core::cell::Cell::new(false);
    let lift = Lift {
        scopes: &scopes,
        place: &place,
        lifted: &lifted,
        names,
    };
    for mut sub in subs {
        lift.select(&mut sub);
    }
    found.get()
}

fn subqueries<'e>(exprs: impl Iterator<Item = &'e Expr>) -> Vec<SelectStatement> {
    let mut subs = Vec::new();
    for e in exprs {
        let _ = e
            .clone()
            .for_each_node_mut::<()>(&mut |_| Ok(()), &mut |s| {
                subs.push(s.clone());
                Ok(())
            });
    }
    subs
}

pub(crate) fn is_aggregate_call(e: &Expr) -> bool {
    match e {
        Expr::FunctionCall { name, .. } => is_aggregate_name(&name.to_ascii_lowercase()),
        Expr::AggregateOrdered { .. } => true,
        _ => false,
    }
}

/// `stmt` with every aggregate a subquery computes over the grouped query's
/// columns alone (`select k, (select sum(v)) from t group by k`) added to
/// `specs` and read in the subquery from the grouped row: PostgreSQL computes
/// it per group of the grouped query, not over the subquery's rows. `None`
/// without one.
pub(super) fn lift(
    stmt: &SelectStatement,
    specs: &mut Vec<super::AggSpec>,
    names: Names<'_>,
) -> Option<SelectStatement> {
    let place: &mut dyn FnMut(&Expr) -> Expr = &mut |call: &Expr| {
        super::collect_aggregates(call, specs);
        super::rewrite_expr(call, crate::group_refs::Keys::NONE, specs)
    };
    let mut s = stmt.clone();
    let scopes = core::cell::RefCell::new(Vec::new());
    let place = core::cell::RefCell::new(place);
    let lifted = core::cell::Cell::new(false);
    let lift = Lift {
        scopes: &scopes,
        place: &place,
        lifted: &lifted,
        names,
    };
    let items = s.items.iter_mut().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    for e in items
        .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
        .chain(&mut s.having)
    {
        let _ = e.for_each_node_mut::<()>(&mut |_| Ok(()), &mut |sub| {
            lift.select(sub);
            Ok(())
        });
    }
    lifted.get().then_some(s)
}

struct Lift<'a, 'p> {
    scopes: &'a core::cell::RefCell<Vec<Scope>>,
    place: &'a core::cell::RefCell<&'p mut dyn FnMut(&Expr) -> Expr>,
    lifted: &'a core::cell::Cell<bool>,
    names: Names<'a>,
}

impl Lift<'_, '_> {
    fn select(&self, s: &mut SelectStatement) {
        // a WITH query does not see the FROM of the statement it heads
        for cte in &mut s.ctes {
            if let spg_sql::ast::CteBody::Select(body) = &mut cte.body {
                self.select(body);
            }
        }
        self.scopes.borrow_mut().push(Scope::of(s, self.names));
        let items = s.items.iter_mut().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let joins = s.from.iter_mut().flat_map(|f| &mut f.joins);
        let ons = joins.filter_map(|j| j.on.as_mut());
        for e in items
            .chain(&mut s.where_)
            .chain(s.group_by.iter_mut().flatten())
            .chain(&mut s.distinct_on)
            .chain(&mut s.having)
            .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
            .chain(ons)
        {
            self.expr(e);
        }
        let from = s.from.iter_mut().flat_map(|f| {
            core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
        });
        for body in from.filter_map(|t| t.lateral_subquery.as_deref_mut()) {
            self.select(body);
        }
        self.scopes.borrow_mut().pop();
        for (_, peer) in &mut s.unions {
            self.select(peer);
        }
    }

    fn expr(&self, e: &mut Expr) {
        // the call under an aggregate's ORDER BY or FILTER is that aggregate,
        // whose level those clauses' columns decide too
        let mut wrapped: Vec<*const Expr> = Vec::new();
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if wrapped.iter().any(|w| core::ptr::eq(*w, n)) {
                    return Ok(());
                }
                let outer = |c: &ColumnName| !self.scopes.borrow().iter().any(|s| s.supplies(c));
                if is_aggregate_call(n) && reads_only(n, &outer, self.names) {
                    *n = (self.place.borrow_mut())(n);
                    self.lifted.set(true);
                } else if let Expr::AggregateOrdered { call, .. } = n {
                    wrapped.push(&raw const **call);
                }
                Ok(())
            },
            &mut |sub| {
                self.select(sub);
                Ok(())
            },
        );
    }
}
