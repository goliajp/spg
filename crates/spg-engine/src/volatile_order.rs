//! A select-list item that draws a sequence, under ORDER BY, is computed
//! as PostgreSQL 18.6 computes it: after the rows are filtered and sorted,
//! one draw per row in the sorted order, for the rows up to the end of
//! LIMIT (OFFSET's skipped rows included). `SELECT x, nextval('s') FROM t
//! WHERE nextval('s') > 0 ORDER BY x` draws every WHERE value first. A
//! sort key that itself draws is drawn once per row, before the sort.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    ColumnName, Expr, FromClause, LimitExpr, Literal, OrderBy, SelectItem, SelectStatement,
    SrcToken, TableRef,
};

use crate::Engine;

impl Engine {
    /// `stmt` as projections over its own rows, when an item draws a
    /// sequence under ORDER BY. One table only: the rows are re-read under
    /// its name, which a join has none of.
    pub(crate) fn postpone_drawing_items(&self, stmt: &SelectStatement) -> Option<SelectStatement> {
        let from = stmt.from.as_ref()?;
        let plain = from.joins.is_empty()
            && from.primary.names_a_relation()
            && !stmt.distinct
            && stmt.distinct_on.is_empty()
            && stmt.unions.is_empty()
            && stmt.ctes.is_empty()
            && stmt.locking.is_none()
            && !stmt.limit_with_ties
            && !crate::aggregate::uses_aggregate_in(stmt, false);
        let drawing = |i: &SelectItem| matches!(i, SelectItem::Expr { expr, .. } if draws(expr));
        let windowed = |i: &SelectItem| matches!(i, SelectItem::Expr { expr, .. } if crate::window::expr_has_window_pub(expr));
        if stmt.order_by.is_empty()
            || !plain
            || !stmt.items.iter().any(drawing)
            || stmt.items.iter().any(windowed)
        {
            return None;
        }
        let table = self
            .active_catalog()
            .get_written(&from.primary.name, from.primary.qualified)?;
        let name = from
            .primary
            .alias
            .clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&from.primary.name)));
        // `*` as the table's columns, so no column of ours shows through it
        let mut items = Vec::with_capacity(stmt.items.len());
        for i in &stmt.items {
            let all = match i {
                SelectItem::Wildcard => true,
                SelectItem::QualifiedWildcard(q) => q.eq_ignore_ascii_case(&name),
                SelectItem::Expr { .. } => false,
            };
            if !all {
                items.push(i.clone());
                continue;
            }
            items.extend(table.schema().columns.iter().map(|c| SelectItem::Expr {
                expr: column(&c.name),
                alias: None,
            }));
        }
        let mut stmt = SelectStatement {
            items,
            ..stmt.clone()
        };
        // the keys as the rows themselves can be sorted by
        let mut keys = Vec::with_capacity(stmt.order_by.len());
        let mut key_draws = false;
        for o in &stmt.order_by {
            let key = match &o.expr {
                Expr::Literal(Literal::Integer(n)) => {
                    let at = usize::try_from(*n).ok()?.checked_sub(1)?;
                    match stmt.items.get(at)? {
                        SelectItem::Expr { expr, .. } => expr.clone(),
                        _ => return None,
                    }
                }
                Expr::Column(c) if c.qualifier.is_none() => stmt
                    .items
                    .iter()
                    .find_map(|i| match i {
                        SelectItem::Expr {
                            expr,
                            alias: Some(a),
                        } if a.eq_ignore_ascii_case(&c.name) => Some(expr.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| o.expr.clone()),
                other => other.clone(),
            };
            key_draws |= draws(&key);
            keys.push(OrderBy {
                expr: key,
                ..o.clone()
            });
        }
        let rows = |items: Vec<SelectItem>| SelectStatement {
            items,
            from: stmt.from.clone(),
            where_: stmt.where_.clone(),
            ..SelectStatement::default()
        };
        if key_draws {
            // each drawing item and key becomes a column of the rows, which
            // the output and the sort then both read
            let mut inner = alloc::vec![SelectItem::Wildcard];
            let mut drawn: Vec<(Expr, String)> = Vec::new();
            for (i, item) in stmt.items.iter_mut().enumerate() {
                if let SelectItem::Expr { expr, alias } = item
                    && draws(expr)
                {
                    let hidden = alloc::format!("__draw{i}");
                    inner.push(SelectItem::Expr {
                        expr: expr.clone(),
                        alias: Some(hidden.clone()),
                    });
                    if alias.is_none() {
                        *alias = spg_sql::ast::figure_column_name(expr);
                    }
                    drawn.push((core::mem::replace(expr, column(&hidden)), hidden));
                }
            }
            for (j, k) in keys.iter_mut().enumerate().filter(|(_, k)| draws(&k.expr)) {
                let hidden = match drawn.iter().find(|(e, _)| *e == k.expr) {
                    Some((_, h)) => h.clone(),
                    None => {
                        let h = alloc::format!("__key{j}");
                        inner.push(SelectItem::Expr {
                            expr: k.expr.clone(),
                            alias: Some(h.clone()),
                        });
                        h
                    }
                };
                k.expr = column(&hidden);
            }
            stmt.order_by = keys;
            stmt.from = Some(over(&name, rows(inner)));
            stmt.where_ = None;
            return Some(stmt);
        }
        let reach = match (&stmt.limit, &stmt.offset) {
            (l, None) => l.clone(),
            (None, Some(_)) => None,
            (Some(LimitExpr::Literal(l)), Some(LimitExpr::Literal(o))) => {
                Some(LimitExpr::Literal(l.checked_add(*o)?))
            }
            _ => return None,
        };
        let sorted = SelectStatement {
            order_by: keys,
            limit: reach,
            ..rows(alloc::vec![SelectItem::Wildcard])
        };
        let projected = SelectStatement {
            from: Some(over(&name, sorted)),
            where_: None,
            order_by: Vec::new(),
            limit: None,
            offset: None,
            ..stmt.clone()
        };
        if stmt.offset.is_none() {
            return Some(projected);
        }
        // OFFSET's rows are drawn too, then left out; each output is read
        // back by a name of its own, as two may share one
        let mut projected = projected;
        let mut outputs = Vec::with_capacity(projected.items.len());
        for (i, item) in projected.items.iter_mut().enumerate() {
            let SelectItem::Expr { expr, alias } = item else {
                return None;
            };
            let shown = alias
                .take()
                .or_else(|| spg_sql::ast::figure_column_name(expr))
                .unwrap_or_else(|| String::from("?column?"));
            let hidden = alloc::format!("__out{i}");
            *alias = Some(hidden.clone());
            outputs.push(SelectItem::Expr {
                expr: column(&hidden),
                alias: Some(shown),
            });
        }
        Some(SelectStatement {
            items: outputs,
            from: Some(over("__drawn", projected)),
            offset: stmt.offset.clone(),
            ..SelectStatement::default()
        })
    }
}

fn over(name: &str, body: SelectStatement) -> FromClause {
    FromClause {
        primary: TableRef {
            name: String::from(name),
            alias: Some(String::from(name)),
            lateral_subquery: Some(Box::new(body)),
            ..TableRef::default()
        },
        joins: Vec::new(),
    }
}

fn column(name: &str) -> Expr {
    Expr::Column(ColumnName {
        token: SrcToken::NONE,
        qualifier: None,
        name: String::from(name),
    })
}

fn draws(e: &Expr) -> bool {
    let mut found = false;
    let mut e = e.clone();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::FunctionCall { name, .. } = n {
                let bare = spg_sql::namespace::bare_of(name).to_ascii_lowercase();
                // as written, or as the per-row draw it became before the run
                found |= matches!(
                    bare.as_str(),
                    "nextval" | "setval" | "__nextval_draw" | "__setval_draw"
                );
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}
