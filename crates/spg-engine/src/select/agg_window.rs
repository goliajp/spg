//! Window functions over an aggregated query: the aggregation runs first,
//! in a derived subquery, and the windows over its rows.

use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, SelectStatement, TableRef};

/// v7.37 D.23 — is this expression a bare (non-window) aggregate call?
fn expr_is_aggregate_call(e: &Expr) -> bool {
    match e {
        Expr::FunctionCall { name, .. } => crate::aggregate::is_aggregate_name(name),
        Expr::AggregateOrdered { .. } => true,
        _ => false,
    }
}

/// Hand each aggregate call in `e` to `f`; what `f` leaves in its place
/// is not descended into, so an aggregate's own arguments are untouched.
/// The walk knows every kind of node: an aggregate left behind in the
/// outer query would send it back through this rewrite without end.
fn each_aggregate(e: &mut Expr, f: &mut impl FnMut(&mut Expr)) {
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if expr_is_aggregate_call(n) {
                f(n);
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}

fn agg_column(i: usize) -> Expr {
    Expr::Column(ColumnName {
        token: spg_sql::ast::SrcToken::NONE,
        qualifier: None,
        name: alloc::format!("__agg{i}"),
    })
}

/// The distinct aggregate calls in `e`, each hoisted whole.
fn collect_agg_exprs(e: &Expr, out: &mut Vec<Expr>) {
    each_aggregate(&mut e.clone(), &mut |n| {
        if !out.contains(n) {
            out.push(n.clone());
        }
        *n = agg_column(0);
    });
}

/// Replace each aggregate call in `aggs` with a `Column(__aggN)` reference.
fn replace_agg_exprs(e: &mut Expr, aggs: &[Expr]) {
    each_aggregate(e, &mut |n| {
        if let Some(i) = aggs.iter().position(|a| a == n) {
            *n = agg_column(i);
        }
    });
}

/// v7.37 D.23 — window functions run AFTER GROUP BY aggregation. Rewrite
/// `SELECT g, sum(v), rank() OVER (ORDER BY sum(v)) FROM t GROUP BY g` into an
/// aggregate derived subquery (`SELECT g, sum(v) AS __agg0 FROM t GROUP BY g`) +
/// an outer window query over it (`SELECT g, __agg0, rank() OVER (ORDER BY
/// __agg0) FROM (...) __aggwin`), which the window-over-derived path (D.13) runs.
/// Returns None outside the bounded subset (leaves current behaviour). Only fires
/// on the currently-erroring agg+window+GROUP BY shape → cannot regress working
/// window-only / aggregate-only queries.
pub(super) fn rewrite_agg_before_window(stmt: &SelectStatement) -> Option<SelectStatement> {
    if !(crate::aggregate::uses_aggregate(stmt) || stmt.group_by.is_some()) {
        return None;
    }
    // Bounded subset: no set-ops; GROUP BY keys must be simple columns.
    if !stmt.unions.is_empty() {
        return None;
    }
    let group_cols: Vec<Expr> = stmt.group_by.clone().unwrap_or_default();
    if group_cols.iter().any(|g| !matches!(g, Expr::Column(_))) {
        return None;
    }
    stmt.from.as_ref()?;
    // Collect the aggregate calls to hoist from projection + outer ORDER BY.
    let mut aggs: Vec<Expr> = Vec::new();
    for item in &stmt.items {
        if let SelectItem::Expr { expr, .. } = item {
            collect_agg_exprs(expr, &mut aggs);
        }
    }
    for ob in &stmt.order_by {
        collect_agg_exprs(&ob.expr, &mut aggs);
    }
    // Inner aggregate subquery: every column the outer query reads, as
    // __colN, since a qualifier names a table the derived rows no longer
    // come from, and each aggregate as __aggN.
    let mut keys: Vec<ColumnName> = group_cols
        .iter()
        .filter_map(|g| match g {
            Expr::Column(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    keys.extend(ungrouped_columns(stmt, &aggs));
    let mut inner_items: Vec<SelectItem> = Vec::new();
    for (i, c) in keys.iter().enumerate() {
        inner_items.push(SelectItem::Expr {
            expr: Expr::Column(c.clone()),
            alias: Some(alloc::format!("__col{i}")),
        });
    }
    for (i, a) in aggs.iter().enumerate() {
        inner_items.push(SelectItem::Expr {
            expr: a.clone(),
            alias: Some(alloc::format!("__agg{i}")),
        });
    }
    let inner = SelectStatement {
        items: inner_items,
        distinct: false,
        distinct_on: Vec::new(),
        unions: Vec::new(),
        order_by: Vec::new(),
        limit: None,
        offset: None,
        limit_with_ties: false,
        window_check_exprs: Vec::new(),
        ..stmt.clone()
    };
    let derived = TableRef {
        qualified: false,
        token: spg_sql::ast::SrcToken::NONE,
        name: "__aggwin".into(),
        alias: Some("__aggwin".into()),
        only: false,
        as_of_segment: None,
        unnest_expr: None,
        unnest_column_aliases: Vec::new(),
        with_ordinality: false,
        generate_series_args: None,
        lateral_subquery: Some(alloc::boxed::Box::new(inner)),
        jsonb_each_text_arg: None,
        table_fn_call: None,
        rows_from: None,
        json_table: None,
        scalar_fn_item: false,
        ..Default::default()
    };
    // Outer window query over the derived rows: aggregates → __aggN column refs.
    let mut outer_items = stmt.items.clone();
    for item in &mut outer_items {
        if let SelectItem::Expr { expr, alias } = item {
            // Preserve PG's column label for a bare aggregate projection.
            if alias.is_none()
                && let Expr::FunctionCall { name, .. } = expr
                && crate::aggregate::is_aggregate_name(name)
            {
                *alias = Some(name.to_ascii_lowercase());
            }
            if alias.is_none()
                && let Expr::Column(c) = expr
            {
                *alias = Some(c.name.clone());
            }
            to_derived(expr, &aggs, &keys);
        }
    }
    let mut outer_order = stmt.order_by.clone();
    for ob in &mut outer_order {
        to_derived(&mut ob.expr, &aggs, &keys);
    }
    let mut outer_distinct_on = stmt.distinct_on.clone();
    for e in &mut outer_distinct_on {
        to_derived(e, &aggs, &keys);
    }
    Some(SelectStatement {
        where_token: spg_sql::ast::SrcToken::NONE,
        having_token: spg_sql::ast::SrcToken::NONE,
        locking: None,
        ctes: Vec::new(),
        distinct: stmt.distinct,
        distinct_on: outer_distinct_on,
        items: outer_items,
        from: Some(FromClause {
            primary: derived,
            joins: Vec::new(),
        }),
        where_: None,
        group_by: None,
        group_by_all: false,
        having: None,
        unions: Vec::new(),
        order_by: outer_order,
        limit: stmt.limit.clone(),
        offset: stmt.offset.clone(),
        limit_with_ties: stmt.limit_with_ties,
        window_check_exprs: Vec::new(),
    })
}

/// The columns the outer query reads outside its aggregates. The derived
/// rows carry them, so the grouped query judges any the grouping does not
/// name as PostgreSQL does (`must appear in the GROUP BY clause`, or
/// licensed by a primary key) instead of the outer query finding no such
/// column.
fn ungrouped_columns(stmt: &SelectStatement, aggs: &[Expr]) -> Vec<ColumnName> {
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let mut out: Vec<ColumnName> = Vec::new();
    for e in items.chain(stmt.order_by.iter().map(|o| &o.expr)) {
        let mut e = e.clone();
        replace_agg_exprs(&mut e, aggs);
        // the walk takes the right-hand side first; its columns, being
        // leaves, come out in reverse written order
        let mut found: Vec<ColumnName> = Vec::new();
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::Column(c) = n
                    && !c.name.is_empty()
                    && !c.name.starts_with("__agg")
                {
                    found.push(c.clone());
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        out.extend(found.into_iter().rev());
    }
    out
}

/// Whether two references name the same column: one name, and the same
/// qualifier when both have one.
fn same(a: &ColumnName, b: &ColumnName) -> bool {
    a.name.eq_ignore_ascii_case(&b.name)
        && match (&a.qualifier, &b.qualifier) {
            (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
            _ => true,
        }
}

/// An outer expression over the derived rows: aggregates read as
/// `__aggN`, the columns `keys` lists as `__colN`.
fn to_derived(e: &mut Expr, aggs: &[Expr], keys: &[ColumnName]) {
    replace_agg_exprs(e, aggs);
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::Column(c) = n
                && let Some(i) = keys.iter().position(|k| same(k, c))
            {
                *n = Expr::Column(ColumnName {
                    token: spg_sql::ast::SrcToken::NONE,
                    qualifier: None,
                    name: alloc::format!("__col{i}"),
                });
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}
