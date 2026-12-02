//! The query `(c, d) = (SELECT …)` reads its values from.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::ast::{ColumnName, Expr, FromClause, SelectItem, SelectStatement, SrcToken, TableRef};

/// A query for each column of `q`, which has `n` when a `*` hides how
/// many: `q` with that item alone, unless its other items say which rows
/// it gives.
pub(super) fn each_column(q: SelectStatement, n: usize) -> Vec<Expr> {
    let hidden = (q.items.iter()).any(|i| !matches!(i, SelectItem::Expr { .. }));
    let whole = hidden
        || q.distinct
        || !q.unions.is_empty()
        || (q.order_by.iter()).any(|o| matches!(o.expr, Expr::Literal(_)));
    let one = |i: usize| {
        if !whole {
            let mut one = q.clone();
            one.items = alloc::vec![q.items[i].clone()];
            return one;
        }
        let names: Vec<String> = (0..n.max(q.items.len())).map(|i| format!("c{i}")).collect();
        SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: Expr::Column(ColumnName {
                    token: SrcToken::NONE,
                    qualifier: None,
                    name: names[i].clone(),
                }),
                alias: None,
            }],
            from: Some(FromClause {
                primary: TableRef {
                    name: String::from("row"),
                    alias: Some(String::from("row")),
                    unnest_column_aliases: names,
                    lateral_subquery: Some(Box::new(q.clone())),
                    ..Default::default()
                },
                joins: Vec::new(),
            }),
            ..Default::default()
        }
    };
    let width = if hidden { n } else { q.items.len() };
    (0..width)
        .map(|i| Expr::ScalarSubquery(Box::new(one(i))))
        .collect()
}
