//! The ORDER BY legality rules checked before anything sorts.

use spg_sql::ast::{ColumnName, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::ColumnSchema;

use super::implicit_output_label;

/// The select-list entry `e` stands for: the item at a position, or the
/// one an output name labels; none for any other expression.
pub(crate) fn named_item(
    stmt: &spg_sql::ast::SelectStatement,
    e: &spg_sql::ast::Expr,
) -> Option<spg_sql::ast::Expr> {
    use spg_sql::ast::{Expr, Literal, SelectItem};
    let found = match e {
        Expr::Literal(Literal::Integer(n)) => stmt.items.get(usize::try_from(*n).ok()?.checked_sub(1)?),
        Expr::Column(c) if c.qualifier.is_none() => stmt.items.iter().find(|i| {
            matches!(i, SelectItem::Expr { alias: Some(a), .. } if a.eq_ignore_ascii_case(&c.name))
        }),
        _ => None,
    };
    match found? {
        SelectItem::Expr { expr, .. } => Some(expr.clone()),
        _ => None,
    }
}

/// An ORDER BY name two different output columns carry, which PostgreSQL
/// refuses as `ORDER BY "id" is ambiguous`.
pub(crate) fn ambiguous_output_name(stmt: &SelectStatement) -> Option<&ColumnName> {
    stmt.order_by.iter().find_map(|o| {
        let Expr::Column(c) = &o.expr else {
            return None;
        };
        let mut hits = stmt.items.iter().filter_map(|i| match i {
            SelectItem::Expr { expr, alias } => alias
                .clone()
                .or_else(|| implicit_output_label(expr))
                .filter(|l| c.qualifier.is_none() && l.eq_ignore_ascii_case(&c.name))
                .map(|_| expr),
            _ => None,
        });
        let first = hits.next()?;
        hits.any(|e| e != first).then_some(c)
    })
}

impl crate::Engine {
    /// [`check_order_by_legality`] over the statement's FROM columns, under
    /// the session's dialect.
    pub(crate) fn check_order_by_legal(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), crate::EngineError> {
        let catalog = self.active_catalog();
        let mysql = self.sess().speaks_mysql;
        if mysql
            && let Some(result) =
                super::mysql_distinct::check(stmt, catalog, self.session_param("spg.database"))
        {
            return result;
        }
        check_order_by_legality(stmt, &crate::select::from_columns(catalog, stmt), mysql)
    }
}

type Shape = (Expr, Option<alloc::string::String>);

/// A sort key with every `COLLATE` taken out, and the collation named: the
/// key's own, else the outermost one inside. The parser lifts a `COLLATE`
/// anywhere in a sort key into the key, so a select-list entry is compared
/// in the same shape.
fn key_shape(e: &Expr, collation: Option<&alloc::string::String>) -> Shape {
    let mut e = e.clone();
    let mut coll = collation.cloned();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            while let Expr::Collate {
                expr, collation, ..
            } = n
            {
                coll.get_or_insert_with(|| collation.clone());
                *n = core::mem::replace(expr.as_mut(), Expr::Literal(Literal::Null));
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    (e, coll)
}

/// v7.39 (round 232) — the ORDER BY legality rules PG enforces before it
/// sorts anything. SPG accepted all three of these and silently answered
/// something; PG rejects each by name (42P10 INVALID_COLUMN_REFERENCE),
/// which is what a client branches on.
///
/// * a positional key must name an existing output column;
/// * under SELECT DISTINCT the sort keys must be output columns, because
///   the de-duplication happens before the sort and a key that isn't in
///   the result has no defined value to sort by;
/// * under DISTINCT ON the leading sort keys must come from the
///   DISTINCT ON list, since which row survives per group is decided by
///   that ordering.
///
/// Wording and rules measured off live PG18.4 (r232 probe).
pub(crate) fn check_order_by_legality(
    stmt: &spg_sql::ast::SelectStatement,
    cols: &[ColumnSchema],
    mysql: bool,
) -> Result<(), crate::EngineError> {
    use spg_sql::ast::{Expr, Literal, SelectItem};
    let err = |m: alloc::string::String| Err(crate::EngineError::Unsupported(m));
    if stmt.order_by.is_empty() {
        return Ok(());
    }
    // A wildcard makes the output width unknown here (it expands against
    // the scanned schema), so the positional bound is only checked when
    // every item is explicit.
    check_order_by_positions(stmt)?;
    // Does this sort key name one of the output columns?
    let is_output_column = |e: &Expr| -> bool {
        if matches!(e, Expr::Literal(Literal::Integer(_))) {
            return true; // positional; bounds already checked
        }
        stmt.items.iter().any(|item| match item {
            SelectItem::Expr { expr, alias } => {
                expr == e
                    || match (alias, e) {
                        (Some(a), Expr::Column(c)) => {
                            c.qualifier.is_none() && c.name.eq_ignore_ascii_case(a)
                        }
                        _ => false,
                    }
            }
            // A wildcard puts every scanned column in the output, so any
            // plain column reference is satisfied by it.
            _ => matches!(e, Expr::Column(_)),
        })
    };
    if !stmt.distinct_on.is_empty() {
        // Probed rule (PG18.4): scan the sort keys left to right; until
        // every DISTINCT ON expression has been matched, each key must be
        // one of them. Once they are all accounted for the remaining keys
        // are free — `DISTINCT ON (a) … ORDER BY a, b` is fine while
        // `ORDER BY b, a` is not, and running out of sort keys early
        // (`DISTINCT ON (a, b) … ORDER BY a`) is fine too.
        // both sides compared as the select-list entries they name
        // and a cast to the type its operand already has is the operand
        let canonical = |e: &Expr| {
            let named = named_item(stmt, e).unwrap_or_else(|| e.clone());
            let ty = |e: &Expr| crate::describe::describe_expr_type(e, cols);
            let same = matches!(&named, Expr::Cast { expr, .. }
                if ty(expr).is_some() && ty(expr) == ty(&named));
            match named {
                Expr::Cast { expr, .. } if same => *expr,
                other => other,
            }
        };
        // a sort key's COLLATE is part of it: PG 18.6 refuses
        // `DISTINCT ON (s) … ORDER BY s COLLATE "C"`
        let distinct: alloc::vec::Vec<Shape> = stmt
            .distinct_on
            .iter()
            .map(|d| key_shape(&canonical(d), None))
            .collect();
        let mut matched = alloc::vec![false; stmt.distinct_on.len()];
        for ob in &stmt.order_by {
            if matched.iter().all(|m| *m) {
                break;
            }
            let key = key_shape(&canonical(&ob.expr), ob.collation.as_ref());
            match distinct.iter().position(|d| d == &key) {
                Some(i) => matched[i] = true,
                None => {
                    return err(
                        "SELECT DISTINCT ON expressions must match initial ORDER BY expressions"
                            .into(),
                    );
                }
            }
        }
        return Ok(());
    }
    if stmt.distinct {
        for ob in &stmt.order_by {
            let listed = if mysql {
                is_output_column(&ob.expr)
            } else {
                // PG 18.6: `s COLLATE "C"` is another expression than `s`,
                // a wildcard's columns and the output names included
                let key = key_shape(&ob.expr, ob.collation.as_ref());
                key.1.is_none() && is_output_column(&ob.expr)
                    || stmt.items.iter().any(|i| {
                        matches!(i, SelectItem::Expr { expr, .. } if key_shape(expr, None) == key)
                    })
            };
            if !listed {
                return err(
                    "for SELECT DISTINCT, ORDER BY expressions must appear in select list".into(),
                );
            }
        }
    }
    Ok(())
}

/// v7.39 (round 232) — the positional half of [`check_order_by_legality`],
/// split out because a set-operation wrapper carries its own ORDER BY over
/// the head's output columns but not the head's DISTINCT, so only this part
/// applies there.
pub(crate) fn check_order_by_positions(
    stmt: &spg_sql::ast::SelectStatement,
) -> Result<(), crate::EngineError> {
    use spg_sql::ast::{Expr, Literal, SelectItem};
    // a wildcard's width is unknown until it expands, so the bound is
    // checked only when every item is explicit
    let Some(width) = stmt
        .items
        .iter()
        .all(|i| matches!(i, SelectItem::Expr { .. }))
        .then(|| stmt.items.len())
    else {
        return Ok(());
    };
    for ob in &stmt.order_by {
        if let Expr::Literal(Literal::Integer(n)) = &ob.expr
            && (*n < 1 || *n as usize > width as i64 as usize)
        {
            return Err(crate::EngineError::Unsupported(alloc::format!(
                "ORDER BY position {n} is not in select list"
            )));
        }
        // 7.38.1 S6.1 (gendiff fourth leg, day one) — `ORDER BY -2`
        // parses as unary minus over a literal, so the bare-literal
        // arm above never saw it and SPG silently accepted what PG
        // refuses: `ORDER BY position -2 is not in select list`.
        if let Expr::Unary {
            op: spg_sql::ast::UnOp::Neg,
            expr: inner,
        } = &ob.expr
            && let Expr::Literal(Literal::Integer(n)) = inner.as_ref()
        {
            return Err(crate::EngineError::Unsupported(alloc::format!(
                "ORDER BY position -{n} is not in select list"
            )));
        }
    }
    Ok(())
}
