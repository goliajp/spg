//! `EXISTS (SELECT …)` asks only whether a row comes back, so PostgreSQL
//! 18.6 never computes the subquery's select list, ORDER BY, DISTINCT or
//! GROUP BY keys: `EXISTS (SELECT 1/0 FROM t)` is true over a table with a
//! row, where SPG computed `1/0` and failed. It keeps them where they can
//! change how many rows come back, or whether any does: an aggregate, a
//! set-returning or window function, HAVING, a set operation, OFFSET, or a
//! LIMIT that is not a constant above zero. A WITH query nothing reads is
//! never run either.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, LimitExpr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::{Catalog, ColumnSchema};

use crate::from_names::Names;

mod calls;
mod ctes;
mod inline_ctes;
mod names;
mod outputs;
mod types;
pub(crate) use types::outer_checked;
mod using;
use ctes::drop_unread_ctes;
pub(crate) use names::refuse_missing_names;
use outputs::drop_unread_outputs;
pub(crate) use using::refuse_bad_using;

/// Simplify each EXISTS subquery of a SELECT, UPDATE or DELETE. A `mysql`
/// session compares relation names in any case.
fn simplify(cat: &Catalog, stmt: &mut Statement, mysql: bool) {
    let mut each = |e: &mut Expr| {
        walk(cat, e);
        Ok(())
    };
    let _ = match stmt {
        Statement::Select(s) => {
            inline_ctes::inline_ctes(cat, s, mysql);
            drop_unread_ctes(cat, s);
            drop_unread_outputs(cat, s);
            crate::substitute::walk_select_exprs_mut(s, &mut each)
        }
        Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut each),
        _ => Ok(()),
    };
}

fn walk(cat: &Catalog, e: &mut Expr) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::Exists { subquery, .. } = n
                && only_rows_matter(cat, subquery)
            {
                subquery.items = vec![SelectItem::Expr {
                    expr: Expr::Literal(Literal::Integer(1)),
                    alias: None,
                }];
                subquery.order_by.clear();
                subquery.distinct_on.clear();
                subquery.group_by = None;
            }
            Ok(())
        },
        &mut |sub| {
            drop_unread_ctes(cat, sub);
            drop_unread_outputs(cat, sub);
            let _ = crate::substitute::walk_select_exprs_mut(sub, &mut |e| {
                walk(cat, e);
                Ok(())
            });
            Ok(())
        },
    );
}

/// Whether nothing `s` computes beyond its FROM and WHERE changes whether a
/// row comes back.
fn only_rows_matter(cat: &Catalog, s: &SelectStatement) -> bool {
    let limit_ok = match &s.limit {
        None => true,
        Some(LimitExpr::Literal(n)) => *n > 0,
        Some(_) => false,
    };
    if !limit_ok
        || s.offset.is_some()
        || s.having.is_some()
        || !s.unions.is_empty()
        || s.group_by_all
        || s.limit_with_ties
    {
        return false;
    }
    let listed = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let ordered = s.order_by.iter().map(|o| &o.expr);
    let keys = (s.group_by.iter().flatten()).chain(&s.distinct_on);
    let cols = crate::describe::columns::named(cat, s);
    let dropped: Vec<&Expr> = listed.chain(ordered).chain(keys).collect();
    // what is dropped must still be analysable, as PostgreSQL analyses it
    let Some(scope) = crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)) else {
        return false;
    };
    dropped
        .iter()
        .all(|e| !shapes_rows(cat, s, e) && safe(cat, e, &[&scope], &cols))
}

/// Whether `e` aggregates, returns a set or is a window function.
fn shapes_rows(cat: &Catalog, s: &SelectStatement, e: &Expr) -> bool {
    if crate::aggregate::outer_aggregates::has_own_aggregate(e, s, Names::postgres(cat))
        || crate::select::expr_contains_builtin_srf(e)
    {
        return true;
    }
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        found |= match n {
            Expr::WindowFunction { .. } => true,
            // a user function returning a set
            Expr::FunctionCall { name, .. } => cat.functions_on_path(name).iter().any(|f| {
                f.returns
                    .trim_start()
                    .to_ascii_uppercase()
                    .starts_with("SETOF")
            }),
            _ => false,
        };
    });
    found
}

/// Whether computing `e` can raise no error PostgreSQL's analysis would:
/// arithmetic over literals and columns `scope` names, cast to built-in
/// types and domains, and [`calls::immutable`] calls over `cols` (a missing
/// function, column or type is refused even where nothing computes it).
pub(super) fn safe(
    cat: &Catalog,
    e: &Expr,
    scopes: &[&[(String, Vec<String>)]],
    cols: &[ColumnSchema],
) -> bool {
    let mut ok = true;
    crate::describe::walk_expr(e, &mut |n| {
        ok &= match n {
            Expr::Cast { target, .. } => match target {
                spg_sql::ast::CastTarget::Named(n) => {
                    cat.domain_types().contains_key(n)
                        || crate::conversions::type_name_to_data_type(n).is_some()
                }
                _ => true,
            },
            Expr::Literal(_)
            | Expr::Column(_)
            | Expr::Binary { .. }
            | Expr::Unary { .. }
            | Expr::Case { .. }
            | Expr::IsNull { .. } => true,
            Expr::FunctionCall { .. } => calls::immutable(cat, n, cols),
            _ => false,
        };
    });
    ok && crate::row_stars::resolves(e, scopes)
}
