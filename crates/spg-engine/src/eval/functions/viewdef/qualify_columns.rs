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
