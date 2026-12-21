//! Where EXPLAIN shows a join's WHERE: each condition that reads one FROM
//! item filters that item's scan, as PostgreSQL pushes it down; one that
//! reads several filters the join.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, FromClause, SelectItem, SelectStatement, TableRef};

use super::{
    BuiltPlan, PlanNode, Scan, TargetDisplay, build_plan_tree, named, pg_cond, promoted_key_for,
    scan_node, unqualified, without_conjuncts,
};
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
        let items = self.items_of(&refs, ctes);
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
    target_display: TargetDisplay,
) -> BuiltPlan {
    if let Some(n) = function_scan(engine, t, f) {
        return n.into();
    }
    let Some(inner) = t.lateral_subquery.as_deref() else {
        return scan_node(
            engine,
            Scan {
                name: &named::reached(engine, &t.name, t.qualified),
                alias: t.alias.as_deref(),
                where_: f,
                cte_names,
                index_only: false,
                only: t.only,
                target_display,
            },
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
    .into()
}

pub(super) fn scan_filters(
    engine: &Engine,
    stmt: &SelectStatement,
    from: &FromClause,
    where_eq: &[&Expr],
) -> Split {
    // a WHERE conjunct promoted to a join key no longer appears as a scan filter
    let promoted_all: Vec<&Expr> = (0..from.joins.len())
        .filter(|&i| {
            !from.joins[i]
                .on
                .as_ref()
                .is_some_and(|on| matches!(on, Expr::Binary { op: BinOp::Eq, .. }))
        })
        .filter_map(|i| promoted_key_for(from, i, where_eq))
        .collect();
    let scan_where = without_conjuncts(stmt.where_.as_ref(), &promoted_all);
    engine.split_join_where(
        from,
        scan_where
            .as_ref()
            .or(stmt.where_.as_ref().filter(|_| promoted_all.is_empty())),
        &stmt.ctes,
    )
}

pub(super) fn primary_plan(
    engine: &Engine,
    stmt: &SelectStatement,
    table: &TableRef,
    filter: Option<&Expr>,
    cte_names: &[String],
) -> PlanNode {
    let function = function_scan(engine, table, None).is_some();
    if function || table.lateral_subquery.is_some() {
        return item_plan(engine, table, filter, cte_names, TargetDisplay::Ordinary).node;
    }
    scan_node(
        engine,
        Scan {
            name: &named::reached(engine, &table.name, table.qualified),
            alias: table.alias.as_deref(),
            where_: filter,
            cte_names,
            index_only: engine.stmt_takes_index_only_scan(stmt),
            only: table.only,
            target_display: TargetDisplay::Ordinary,
        },
    )
    .node
}

/// A function in FROM, PostgreSQL's Function Scan on it, its own conditions
/// filtering it; JSON_TABLE and XMLTABLE are Table Function Scans.
pub(super) fn function_scan(engine: &Engine, t: &TableRef, f: Option<&Expr>) -> Option<PlanNode> {
    let called = || {
        let (item, _) = crate::table_fn_shape::function_item(t)?;
        crate::table_fn_shape::call(item).map(|(name, _)| name)
    };
    let name = t.written_function.clone().or_else(called)?;
    let table_fn = matches!(name.as_str(), "json_table" | "xmltable");
    let (kind, shown) = if table_fn {
        ("Table Function Scan", alloc::format!("\"{name}\""))
    } else {
        ("Function Scan", name.clone())
    };
    let alias = match t.alias.as_deref() {
        Some(a) if a != name => alloc::format!(" {a}"),
        _ => String::new(),
    };
    let mut n = PlanNode::new(alloc::format!("{kind} on {shown}{alias}"));
    if let Some(w) = f {
        n.attrs
            .push(alloc::format!("Filter: {}", pg_cond(&unqualified(w))));
    }
    n.cost = Some(super::function_cost::of(engine, t, &name));
    Some(n)
}

impl Engine {
    /// Each FROM item's name and columns.
    fn items_of(&self, refs: &[&TableRef], ctes: &[spg_sql::ast::Cte]) -> Vec<Item> {
        let ctes: Vec<&spg_sql::ast::Cte> = ctes.iter().collect();
        let cat = self.active_catalog();
        let typing = crate::describe::Typing::Static;
        refs.iter()
            .map(|t| Item {
                label: (t.alias.clone())
                    .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name))),
                columns: crate::describe::relation_columns(t, cat, typing, &ctes, 0)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| c.name)
                    .collect(),
            })
            .collect()
    }

    /// A join condition as PostgreSQL shows it: each column under the name of
    /// the FROM item it reads (of the items up to the joined one, `joined`),
    /// and an equality between the joined item and the earlier ones with the
    /// earlier side first.
    pub(crate) fn join_cond(
        &self,
        from: &FromClause,
        joined: usize,
        cond: &Expr,
        ctes: &[spg_sql::ast::Cte],
    ) -> Expr {
        let refs: Vec<&TableRef> = core::iter::once(&from.primary)
            .chain(from.joins.iter().map(|j| &j.table))
            .take(joined + 1)
            .collect();
        let items = self.items_of(&refs, ctes);
        let mut cond = cond.clone();
        crate::expr_analysis::rewrite_nodes_mut(&mut cond, &mut |e| {
            if matches!(e, Expr::Column(c) if c.qualifier.is_none())
                && let Some(i) = owner(e, &items)
                && let Expr::Column(c) = e
            {
                c.qualifier = Some(items[i].label.clone());
            }
            false
        });
        outer_side_first(&mut cond, &items, joined);
        cond
    }
}

fn outer_side_first(e: &mut Expr, items: &[Item], joined: usize) {
    let Expr::Binary { lhs, op, rhs } = e else {
        return;
    };
    match op {
        BinOp::And => {
            outer_side_first(lhs, items, joined);
            outer_side_first(rhs, items, joined);
        }
        BinOp::Eq
            if owner(lhs, items) == Some(joined)
                && owner(rhs, items).is_some_and(|i| i < joined) =>
        {
            core::mem::swap(lhs, rhs);
        }
        _ => {}
    }
}
