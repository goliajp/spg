//! An aggregate a subquery computes over the grouped outer query's columns
//! alone belongs to that outer query, as in PostgreSQL: `select k, (select
//! sum(v)) from t group by k` sums each group of `t`.

use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement};

use super::is_aggregate_name;
use super::ungrouped::Scope;

/// Whether `e` calls an aggregate of `s`'s own: one reading a column `s`'s
/// FROM supplies, or none (`count(*)`). An aggregate of outer columns alone
/// belongs to the enclosing grouped query, and may stand in `s`'s WHERE.
pub(crate) fn has_own_aggregate(e: &Expr, s: &SelectStatement, cat: &spg_storage::Catalog) -> bool {
    let scope = Scope::of(s, cat);
    let outer = |c: &ColumnName| !scope.supplies(c);
    let mut own = false;
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            own |= is_aggregate_call(n) && !reads_only(n, &outer);
            Ok(())
        },
        &mut |_| Ok(()),
    );
    own
}

pub(super) fn is_aggregate_call(e: &Expr) -> bool {
    match e {
        Expr::FunctionCall { name, .. } => is_aggregate_name(&name.to_ascii_lowercase()),
        Expr::AggregateOrdered { .. } => true,
        _ => false,
    }
}

/// Whether `e` reads at least one column and only columns `outer` claims.
pub(super) fn reads_only(e: &Expr, outer: &dyn Fn(&ColumnName) -> bool) -> bool {
    let (mut any, mut all) = (false, true);
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::Column(c) = n {
                any = true;
                all &= outer(c);
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    any && all
}

/// `stmt` with every aggregate a subquery computes over the grouped query's
/// columns alone (`select k, (select sum(v)) from t group by k`) added to
/// `specs` and read in the subquery from the grouped row: PostgreSQL computes
/// it per group of the grouped query, not over the subquery's rows. `None`
/// without one.
pub(super) fn lift(
    stmt: &SelectStatement,
    specs: &mut Vec<super::AggSpec>,
    cat: &spg_storage::Catalog,
) -> Option<SelectStatement> {
    let place: &mut dyn FnMut(&Expr) -> Expr = &mut |call: &Expr| {
        super::collect_aggregates(call, specs);
        super::rewrite_expr(call, &[], specs)
    };
    let mut s = stmt.clone();
    let scopes = core::cell::RefCell::new(Vec::new());
    let place = core::cell::RefCell::new(place);
    let lifted = core::cell::Cell::new(false);
    let lift = Lift {
        scopes: &scopes,
        place: &place,
        lifted: &lifted,
        cat,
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
    cat: &'a spg_storage::Catalog,
}

impl Lift<'_, '_> {
    fn select(&self, s: &mut SelectStatement) {
        self.scopes.borrow_mut().push(Scope::of(s, self.cat));
        let items = s.items.iter_mut().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let joins = s.from.iter_mut().flat_map(|f| &mut f.joins);
        let ons = joins.filter_map(|j| j.on.as_mut());
        for e in items
            .chain(&mut s.where_)
            .chain(s.group_by.iter_mut().flatten())
            .chain(&mut s.having)
            .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
            .chain(ons)
        {
            self.expr(e);
        }
        self.scopes.borrow_mut().pop();
        for (_, peer) in &mut s.unions {
            self.select(peer);
        }
    }

    fn expr(&self, e: &mut Expr) {
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                let outer = |c: &ColumnName| !self.scopes.borrow().iter().any(|s| s.supplies(c));
                if is_aggregate_call(n) && reads_only(n, &outer) {
                    *n = (self.place.borrow_mut())(n);
                    self.lifted.set(true);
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
