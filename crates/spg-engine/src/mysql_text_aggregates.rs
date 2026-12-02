//! A sum, an average, a deviation or a variance of strings, in a MySQL
//! session: MySQL 9.7 reads each string as a DOUBLE (its leading number,
//! with 1292 `Truncated incorrect DOUBLE value` past it) and answers a
//! DOUBLE, where PostgreSQL has no such function over text.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::{Catalog, ColumnSchema, DataType};

/// Each string argument of `stmt`'s numeric aggregates, read as a DOUBLE.
pub(crate) fn rewrite(stmt: &mut Statement, cat: &Catalog) {
    if let Statement::Select(s) = stmt {
        select(s, cat);
    }
}

fn numeric_aggregate(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "sum"
            | "avg"
            | "std"
            | "stddev"
            | "stddev_pop"
            | "stddev_samp"
            | "variance"
            | "var_pop"
            | "var_samp"
    )
}

fn select(s: &mut SelectStatement, cat: &Catalog) {
    for c in &mut s.ctes {
        if let spg_sql::ast::CteBody::Select(q) = &mut c.body {
            select(q, cat);
        }
    }
    for (_, q) in &mut s.unions {
        select(q, cat);
    }
    if let Some(f) = &mut s.from {
        let tables =
            core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table));
        for q in tables.filter_map(|t| t.lateral_subquery.as_deref_mut()) {
            select(q, cat);
        }
    }
    let refs: Vec<&spg_sql::ast::Cte> = s.ctes.iter().collect();
    let cols: Vec<ColumnSchema> = crate::mysql_origins::from_items(s)
        .into_iter()
        .filter_map(|t| {
            let typing = crate::describe_sample::Typing::Static;
            crate::describe::relation_columns(t, cat, typing, &refs, 0)
        })
        .flatten()
        .collect();
    let string = |e: &Expr| {
        matches!(
            crate::describe::describe_expr_type(e, &cols),
            Some(DataType::Text | DataType::Varchar(_) | DataType::Char(_))
        )
    };
    let as_double = |e: &mut Expr| {
        let inner = core::mem::replace(e, Expr::Literal(Literal::Null));
        *e = Expr::Cast {
            expr: Box::new(inner),
            target: CastTarget::Float,
        };
    };
    let items = s.items.iter_mut().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let order = s.order_by.iter_mut().map(|o| &mut o.expr);
    let filters = s.where_.iter_mut().chain(s.having.as_mut());
    for e in items.chain(filters).chain(order) {
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            match n {
                Expr::ScalarSubquery(q)
                | Expr::Exists { subquery: q, .. }
                | Expr::InSubquery { subquery: q, .. }
                | Expr::RowInSubquery { subquery: q, .. }
                | Expr::RowCmpSubquery { subquery: q, .. } => select(q, cat),
                Expr::FunctionCall { name, args, .. } | Expr::WindowFunction { name, args, .. }
                    if numeric_aggregate(name) =>
                {
                    if let [arg] = args.as_mut_slice()
                        && string(arg)
                    {
                        as_double(arg);
                    }
                }
                _ => {}
            }
            false
        });
    }
}
