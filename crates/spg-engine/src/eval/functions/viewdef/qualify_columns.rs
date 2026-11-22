//! A view over more than one relation names each column with the relation
//! it is of, as PostgreSQL 18.6's deparse writes it (`a1.x`, `b1.y`); a
//! merged `USING` column is its left relation's. Where no FROM item, or
//! more than one, has a name, it is left as written.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, JoinKind, SelectItem, SelectStatement};
use spg_storage::Catalog;

/// Qualify the bare columns of `stmt`'s own clauses by its FROM items.
pub(super) fn qualify_columns(stmt: &mut SelectStatement, cat: &Catalog) {
    let Some(scope) = crate::row_stars::from_scope(cat, stmt, &crate::row_stars::ctes_of(stmt))
    else {
        return;
    };
    // a merged USING column is the left relation's, but a RIGHT or FULL join's is not
    let joins = || stmt.from.iter().flat_map(|f| f.joins.iter());
    let merged_by = |left: bool| -> Vec<String> {
        joins()
            .filter(|j| left != matches!(j.kind, JoinKind::Right | JoinKind::FullOuter))
            .flat_map(|j| j.using_cols.iter().flatten().cloned())
            .collect()
    };
    let (using, unshown) = (merged_by(true), merged_by(false));
    let owner = |name: &str| -> Option<String> {
        let mut has = scope
            .iter()
            .filter(|(_, cols)| cols.iter().any(|c| c.eq_ignore_ascii_case(name)));
        let first = has.next()?;
        let named = |list: &[String]| list.iter().any(|u| u.eq_ignore_ascii_case(name));
        if named(&unshown) {
            return None;
        }
        (named(&using) || has.next().is_none()).then(|| first.0.clone())
    };
    let qualify = |e: &mut Expr| {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let Expr::Column(c) = n
                    && c.qualifier.is_none()
                    && let Some(q) = owner(&c.name)
                {
                    c.qualifier = Some(q);
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    };
    for item in &mut stmt.items {
        if let SelectItem::Expr { expr, .. } = item {
            qualify(expr);
        }
    }
    if let Some(from) = &mut stmt.from {
        for j in &mut from.joins {
            if let Some(on) = &mut j.on {
                qualify(on);
            }
        }
    }
    for e in (stmt.where_.iter_mut()).chain(stmt.having.iter_mut()) {
        qualify(e);
    }
    for g in stmt.group_by.iter_mut().flatten() {
        qualify(g);
    }
    for o in &mut stmt.order_by {
        qualify(&mut o.expr);
    }
}

/// An ORDER BY or GROUP BY entry naming an output is that output's
/// expression, as PostgreSQL 18.6 stores and writes it (`ORDER BY (x + 1)`
/// for `x + 1 AS s … ORDER BY s`): an output name outranks a column in ORDER
/// BY, a column outranks it in GROUP BY.
pub(super) fn resolve_output_names(stmt: &mut SelectStatement, cat: &Catalog) {
    let columns: Vec<String> =
        crate::row_stars::from_scope(cat, stmt, &crate::row_stars::ctes_of(stmt))
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(_, cols)| cols)
            .collect();
    let outputs: Vec<(String, Expr)> = (stmt.items.iter())
        .filter_map(|i| match i {
            SelectItem::Expr {
                expr,
                alias: Some(a),
            } => Some((a.clone(), expr.clone())),
            _ => None,
        })
        .collect();
    let output = |e: &Expr, column_first: bool| match e {
        Expr::Column(c) if c.qualifier.is_none() => {
            let is_column = columns.iter().any(|k| k.eq_ignore_ascii_case(&c.name));
            (!(column_first && is_column))
                .then(|| {
                    outputs
                        .iter()
                        .find(|(a, _)| a.eq_ignore_ascii_case(&c.name))
                })
                .flatten()
                .map(|(_, e)| e.clone())
        }
        _ => None,
    };
    for o in &mut stmt.order_by {
        if let Some(e) = output(&o.expr, false) {
            o.expr = e;
        }
    }
    for g in stmt.group_by.iter_mut().flatten() {
        if let Some(e) = output(g, true) {
            *g = e;
        }
    }
}

/// Qualify the bare columns of every subquery of `stmt` by the nearest
/// FROM that has them, its own first, then each enclosing query's, as
/// PostgreSQL writes every column of a subquery (`WHERE (b1.y = a1.x)`).
pub(super) fn qualify_subqueries(stmt: &mut SelectStatement, cat: &Catalog) {
    let own = crate::row_stars::from_scope(cat, stmt, &crate::row_stars::ctes_of(stmt))
        .unwrap_or_default();
    derived_tables(stmt, cat, &[]);
    each_own_expr(stmt, &mut |e| {
        let _: Result<(), ()> = e.for_each_node_mut(&mut |_| Ok(()), &mut |sub| {
            sub_level(sub, cat, core::slice::from_ref(&own));
            Ok(())
        });
    });
}

fn sub_level(s: &mut SelectStatement, cat: &Catalog, enclosing: &[crate::row_stars::Scope]) {
    derived_tables(s, cat, enclosing);
    let Some(own) = crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)) else {
        return;
    };
    let mut levels: Vec<crate::row_stars::Scope> = alloc::vec![own];
    levels.extend(enclosing.iter().cloned());
    let owner = |name: &str| -> Option<String> {
        let level = levels.iter().find(|l| {
            l.iter()
                .any(|(_, cols)| cols.iter().any(|c| c.eq_ignore_ascii_case(name)))
        })?;
        let mut has = level
            .iter()
            .filter(|(_, cols)| cols.iter().any(|c| c.eq_ignore_ascii_case(name)));
        let first = has.next()?;
        has.next().is_none().then(|| first.0.clone())
    };
    each_own_expr(s, &mut |e| {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let Expr::Column(c) = n
                    && c.qualifier.is_none()
                    && let Some(q) = owner(&c.name)
                {
                    c.qualifier = Some(q);
                }
                Ok(())
            },
            &mut |sub| {
                sub_level(sub, cat, &levels);
                Ok(())
            },
        );
    });
}

/// The FROM subqueries of `s`, each a level of its own: a LATERAL one also
/// reads the items before it, as each reads the queries enclosing `s`.
fn derived_tables(s: &mut SelectStatement, cat: &Catalog, enclosing: &[crate::row_stars::Scope]) {
    let Some(from) = &mut s.from else {
        return;
    };
    let items =
        core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
    let mut before: crate::row_stars::Scope = Vec::new();
    for t in items {
        let xml = t.wrapped_xml_table().is_some();
        let lateral = t.lateral;
        if let Some(q) = t.lateral_subquery.as_deref_mut()
            && !xml
        {
            let mut outer: Vec<crate::row_stars::Scope> = Vec::new();
            if lateral {
                outer.push(before.clone());
            }
            outer.extend(enclosing.iter().cloned());
            sub_level(q, cat, &outer);
        }
        if let Some(item) = crate::row_stars::from_scope(
            cat,
            &SelectStatement {
                from: Some(spg_sql::ast::FromClause {
                    primary: t.clone(),
                    joins: Vec::new(),
                }),
                ..Default::default()
            },
            &Vec::new(),
        ) {
            before.extend(item);
        }
    }
}

/// Each expression `s` holds in its own clauses.
fn each_own_expr(s: &mut SelectStatement, f: &mut impl FnMut(&mut Expr)) {
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            f(expr);
        }
    }
    if let Some(from) = &mut s.from {
        for j in &mut from.joins {
            if let Some(on) = &mut j.on {
                f(on);
            }
        }
    }
    for e in (s.where_.iter_mut()).chain(s.having.iter_mut()) {
        f(e);
    }
    for g in s.group_by.iter_mut().flatten() {
        f(g);
    }
    for o in &mut s.order_by {
        f(&mut o.expr);
    }
}

/// Drop every column's qualifier in `stmt`'s own clauses (a subquery's
/// are its own business).
pub(super) fn viewdef_unqualify(stmt: &mut spg_sql::ast::SelectStatement) {
    let mut exprs: Vec<&mut spg_sql::ast::Expr> = stmt
        .items
        .iter_mut()
        .filter_map(|i| match i {
            spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(stmt.where_.iter_mut().chain(stmt.having.iter_mut()));
    exprs.extend(stmt.group_by.iter_mut().flatten());
    exprs.extend(stmt.order_by.iter_mut().map(|o| &mut o.expr));
    for e in exprs {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let spg_sql::ast::Expr::Column(c) = n {
                    c.qualifier = None;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
}
