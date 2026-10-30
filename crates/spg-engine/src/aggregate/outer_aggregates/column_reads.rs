//! The columns an expression reads from outside it: a subquery in it reads
//! those its own FROM does not supply.

use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement};

use super::Scope;

/// Whether `e` reads at least one column and only columns `outer` claims;
/// a subquery in `e` reads those its own FROM does not supply
/// (`sum((select t.v))` reads `t.v`).
pub(in crate::aggregate) fn reads_only(
    e: &Expr,
    outer: &dyn Fn(&ColumnName) -> bool,
    cat: &spg_storage::Catalog,
) -> bool {
    let (mut any, mut all) = (false, true);
    let mut see = |c: &ColumnName| {
        any = true;
        all &= outer(c);
    };
    expr_reads(e, &mut Vec::new(), cat, &mut see);
    any && all
}

/// Whether `s` reads a column from outside it, in a nested subquery too.
/// A scope whose columns are not knowable supplies every bare name.
pub(crate) fn reads_outside(s: &SelectStatement, cat: &spg_storage::Catalog) -> bool {
    let mut any = false;
    select_reads(s, &mut Vec::new(), cat, false, &mut |_, _| any = true);
    any
}

/// Each column `s` reads from outside it, as `reads_outside` finds them,
/// and whether it stands in a FROM-position call's argument.
pub(crate) fn outside_reads(
    s: &SelectStatement,
    cat: &spg_storage::Catalog,
    see: &mut dyn FnMut(&ColumnName, bool),
) {
    select_reads(s, &mut Vec::new(), cat, false, see);
}

pub(super) fn expr_reads(
    e: &Expr,
    scopes: &mut Vec<Scope>,
    cat: &spg_storage::Catalog,
    see: &mut dyn FnMut(&ColumnName),
) {
    reads_in(e, scopes, cat, false, &mut |c, _| see(c));
}

fn reads_in(
    e: &Expr,
    scopes: &mut Vec<Scope>,
    cat: &spg_storage::Catalog,
    in_arg: bool,
    see: &mut dyn FnMut(&ColumnName, bool),
) {
    let mut subs = Vec::new();
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::Column(c) = n
                && !scopes.iter().any(|s| s.supplies(c))
            {
                see(c, in_arg);
            }
            Ok(())
        },
        &mut |s| {
            subs.push(s.clone());
            Ok(())
        },
    );
    for s in &subs {
        select_reads(s, scopes, cat, in_arg, see);
    }
}

fn select_reads(
    s: &SelectStatement,
    scopes: &mut Vec<Scope>,
    cat: &spg_storage::Catalog,
    in_arg: bool,
    see: &mut dyn FnMut(&ColumnName, bool),
) {
    for cte in &s.ctes {
        if let spg_sql::ast::CteBody::Select(body) = &cte.body {
            select_reads(body, scopes, cat, in_arg, see);
        }
    }
    scopes.push(Scope::of(s, cat));
    // a `q.*` reads its relation's columns
    for i in &s.items {
        if let SelectItem::QualifiedWildcard(q) = i {
            let c = ColumnName::qualified(q.as_str(), "*");
            if !scopes.iter().any(|s| s.supplies(&c)) {
                see(&c, in_arg);
            }
        }
    }
    let items = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let joins = s.from.iter().flat_map(|f| &f.joins);
    for e in items
        .chain(&s.where_)
        .chain(s.group_by.iter().flatten())
        .chain(&s.having)
        .chain(s.order_by.iter().map(|o| &o.expr))
        .chain(joins.clone().filter_map(|j| j.on.as_ref()))
    {
        reads_in(e, scopes, cat, in_arg, see);
    }
    for a in crate::from_call_args::all(s) {
        reads_in(a, scopes, cat, true, see);
    }
    let from = s.from.iter().map(|f| &f.primary);
    for body in from
        .chain(joins.map(|j| &j.table))
        .filter_map(|t| t.lateral_subquery.as_deref())
    {
        select_reads(body, scopes, cat, in_arg, see);
    }
    scopes.pop();
    for (_, peer) in &s.unions {
        select_reads(peer, scopes, cat, in_arg, see);
    }
}
