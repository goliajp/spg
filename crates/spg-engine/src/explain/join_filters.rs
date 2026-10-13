//! Where EXPLAIN shows a join's WHERE: each condition that reads one FROM
//! item filters that item's scan, as PostgreSQL pushes it down; one that
//! reads several filters the join.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, FromClause, SelectItem, TableRef};

use super::{PlanNode, build_plan_tree, scan_node, unqualified};
use crate::Engine;

/// The WHERE of a join, divided: the conditions of each FROM item (the
/// primary first, then each joined item), and the rest.
pub(crate) struct Split {
    pub(crate) items: Vec<Option<Expr>>,
    pub(crate) rest: Option<Expr>,
}

/// One FROM item: the name it is read by and its columns.
struct Item {
    label: String,
    columns: Vec<String>,
}

fn and(a: Option<Expr>, b: Expr) -> Option<Expr> {
    Some(match a {
        Some(a) => Expr::Binary {
            lhs: alloc::boxed::Box::new(a),
            op: BinOp::And,
            rhs: alloc::boxed::Box::new(b),
        },
        None => b,
    })
}

impl Engine {
    pub(crate) fn split_join_where(
        &self,
        from: &FromClause,
        where_: Option<&Expr>,
        ctes: &[spg_sql::ast::Cte],
    ) -> Split {
        let refs: Vec<&TableRef> = core::iter::once(&from.primary)
            .chain(from.joins.iter().map(|j| &j.table))
            .collect();
        let mut split = Split {
            items: refs.iter().map(|_| None).collect(),
            rest: None,
        };
        let Some(w) = where_ else {
            return split;
        };
        if refs.len() == 1 {
            split.items[0] = Some(w.clone());
            return split;
        }
        let ctes: Vec<&spg_sql::ast::Cte> = ctes.iter().collect();
        let cat = self.active_catalog();
        let items: Vec<Item> = refs
            .iter()
            .map(|t| Item {
                label: t
                    .alias
                    .clone()
                    .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name))),
                columns: crate::describe::relation_columns(
                    t,
                    cat,
                    crate::describe::Typing::Static,
                    &ctes,
                    0,
                )
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.name)
                .collect(),
            })
            .collect();
        for c in crate::reorder::split_and_conjunctions(w) {
            match owner(c, &items) {
                Some(i) => split.items[i] = and(split.items[i].take(), c.clone()),
                None => split.rest = and(split.rest.take(), c.clone()),
            }
        }
        split
    }
}

/// The one FROM item every column `c` reads belongs to, if there is one.
fn owner(c: &Expr, items: &[Item]) -> Option<usize> {
    if crate::expr_has_subquery(c) {
        return None;
    }
    let mut found: Option<usize> = None;
    let mut alone = true;
    crate::visit_expr_columns_and_subqueries(
        c,
        &mut |col: &spg_sql::ast::ColumnName| {
            let hits: Vec<usize> = (0..items.len())
                .filter(|&i| match col.qualifier.as_deref() {
                    // `s.t.c` is qualified by the relation `t`
                    Some(q) => items[i]
                        .label
                        .eq_ignore_ascii_case(q.rsplit('.').next().unwrap_or(q)),
                    None => items[i]
                        .columns
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&col.name)),
                })
                .collect();
            match (hits.as_slice(), found) {
                ([i], None) => found = Some(*i),
                ([i], Some(f)) if *i == f => {}
                _ => alone = false,
            }
        },
        &mut |_| {},
    );
    found.filter(|_| alone)
}

/// A FROM item's plan, its own conditions on its scan; a derived table that
/// only selects shows them on the scan it pulls up, as PostgreSQL does.
pub(super) fn item_plan(
    engine: &Engine,
    t: &TableRef,
    f: Option<&Expr>,
    cte_names: &[String],
) -> PlanNode {
    let Some(inner) = t.lateral_subquery.as_deref() else {
        return scan_node(
            engine,
            &t.name,
            t.alias.as_deref(),
            f,
            cte_names,
            false,
            t.only,
        );
    };
    let simple = inner.group_by.is_none()
        && inner.having.is_none()
        && !inner.distinct
        && inner.limit.is_none()
        && inner.unions.is_empty()
        && inner
            .items
            .iter()
            .all(|i| matches!(i, SelectItem::Wildcard));
    match f.filter(|_| simple) {
        Some(f) => {
            let mut inner = inner.clone();
            inner.where_ = and(inner.where_.take(), unqualified(f));
            build_plan_tree(&inner, engine)
        }
        None => build_plan_tree(inner, engine),
    }
}
