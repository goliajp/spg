//! Whether a subquery reads nothing from outside itself, so that it can
//! run once per statement rather than once per outer row, as
//! PostgreSQL's InitPlan does. Only a sure answer counts: a bare name its
//! own FROM does not supply, a FROM whose columns cannot be listed, or a
//! node the column walk cannot read all answer no, which costs a
//! re-evaluation and never a wrong row.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, LimitExpr, SelectItem, SelectStatement};
use spg_storage::Catalog;

/// The expressions that evaluate in `s`'s own scope.
pub(crate) fn own_exprs(s: &SelectStatement) -> Vec<&Expr> {
    own_exprs_iter(s).collect()
}

pub(crate) fn own_exprs_iter(s: &SelectStatement) -> impl Iterator<Item = &Expr> {
    let items = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let ons = s
        .from
        .iter()
        .flat_map(|f| f.joins.iter())
        .filter_map(|j| j.on.as_ref());
    items
        .chain(ons)
        .chain(s.where_.as_ref())
        .chain(s.group_by.iter().flatten())
        .chain(s.having.as_ref())
        .chain(s.order_by.iter().map(|o| &o.expr))
        .chain(s.distinct_on.iter())
        .chain(crate::from_call_args::all(s))
}

pub(crate) fn provably_uncorrelated(s: &SelectStatement, cat: &Catalog) -> bool {
    provably_uncorrelated_as(s, cat, false)
}

/// [`provably_uncorrelated`], a bare name placed whatever its case when
/// `fold` (MySQL compares column names without case).
pub(crate) fn provably_uncorrelated_as(s: &SelectStatement, cat: &Catalog, fold: bool) -> bool {
    let bounded = |l: &Option<LimitExpr>| matches!(l, None | Some(LimitExpr::Literal(_)));
    if crate::subquery::select_is_correlated(s) || !bounded(&s.limit) || !bounded(&s.offset) {
        return false;
    }
    let Some(names) = crate::subquery::inner_scope_column_names(s, cat) else {
        return false;
    };
    let derived = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .filter_map(|t| t.lateral_subquery.as_deref());
    let mut sure = derived
        .into_iter()
        .all(|d| provably_uncorrelated_as(d, cat, fold));
    let mut subs_sure = true;
    for e in own_exprs(s) {
        crate::expr_analysis::visit_expr_columns_and_subqueries(
            e,
            &mut |c| {
                // an engine-made name (a grouping key) may stand for an
                // outer column, so it is not placed
                let folded = fold && names.iter().any(|n| n.eq_ignore_ascii_case(&c.name));
                let placed = c.qualifier.is_some() || names.contains(&c.name) || folded;
                sure &= !c.name.is_empty() && placed;
            },
            &mut |sub| subs_sure &= provably_uncorrelated_as(sub, cat, fold),
        );
    }
    let ctes_sure = s.ctes.iter().all(|c| match &c.body {
        spg_sql::ast::CteBody::Select(b) => provably_uncorrelated_as(b, cat, fold),
        _ => false,
    });
    sure && subs_sure
        && ctes_sure
        && s.unions
            .iter()
            .all(|(_, u)| provably_uncorrelated_as(u, cat, fold))
}
