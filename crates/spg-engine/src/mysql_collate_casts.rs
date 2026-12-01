//! A COLLATE on a value that is no string, in a MySQL session: MySQL 9.7
//! reads the value as a string first (`si collate utf8mb4_bin` is the text
//! `'1'`), where PostgreSQL refuses the collation on the type.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{Catalog, ColumnSchema};

/// Each COLLATE of `stmt` on a value no collation applies to, on its text instead.
pub(crate) fn rewrite(stmt: &mut Statement, cat: &Catalog) {
    if let Statement::Select(s) = stmt {
        select(s, cat);
    }
}

fn select(s: &mut SelectStatement, cat: &Catalog) {
    let refs: Vec<&spg_sql::ast::Cte> = s.ctes.iter().collect();
    let cols: Vec<ColumnSchema> = crate::mysql_origins::from_items(s)
        .into_iter()
        .filter_map(|t| {
            let typing = crate::describe_sample::Typing::Static;
            crate::describe::relation_columns(t, cat, typing, &refs, 0)
        })
        .flatten()
        .collect();
    let as_text = |e: &mut Expr| {
        let inner = core::mem::replace(e, Expr::Literal(spg_sql::ast::Literal::Null));
        *e = Expr::Cast {
            expr: Box::new(inner),
            target: CastTarget::Text,
        };
    };
    let collatable = |e: &Expr| {
        crate::describe::describe_expr_type(e, &cols)
            .is_none_or(|t| crate::collate::is_collatable(&t))
    };
    // ORDER BY keeps its COLLATE on the term
    for o in &mut s.order_by {
        if o.collation.is_some() && !collatable(&o.expr) {
            as_text(&mut o.expr);
        }
    }
    let items = s.items.iter_mut().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let order = s.order_by.iter_mut().map(|o| &mut o.expr);
    for e in items.chain(s.where_.as_mut()).chain(order) {
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            if let Expr::Collate { expr, .. } = n
                && !collatable(expr)
            {
                as_text(expr);
            }
            false
        });
    }
}
