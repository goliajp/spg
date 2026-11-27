//! `x IN (SELECT c …)`, `(x, y) IN (SELECT c, d …)` and `(x, y) = (SELECT
//! c, d …)`, each pair refused as `x = c` is before any row: PostgreSQL
//! finds no `integer = text` there either, where SPG read the text as a
//! number. Only a subquery whose items are its own columns, `*`, casts or
//! constants is typed here; anything else is left to the rows.

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, ColumnName, Expr, SelectItem, SelectStatement, SrcToken};
use spg_storage::{Catalog, ColumnSchema};

use crate::EngineError;

/// The compared pairs of `e`, the subquery's outputs typed, refused as
/// the same comparison of two columns is.
pub(super) fn check(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    let (row, op, sub): (Vec<&Expr>, BinOp, &SelectStatement) = match e {
        // NOT IN is NOT (x = ANY …): `=` either way
        Expr::InSubquery { expr, subquery, .. } => (alloc::vec![&**expr], BinOp::Eq, subquery),
        Expr::RowInSubquery { row, subquery, .. } => (row.iter().collect(), BinOp::Eq, subquery),
        Expr::RowCmpSubquery { row, op, subquery } => (row.iter().collect(), *op, subquery),
        _ => return Ok(()),
    };
    let Some(outputs) = own_outputs(sub, cat).filter(|o| o.len() == row.len()) else {
        return Ok(());
    };
    let mut scope = cols.to_vec();
    let mut pairs = Vec::with_capacity(row.len());
    for (i, (x, mut out)) in row.into_iter().zip(outputs).enumerate() {
        out.name = format!("\u{1}sub{i}");
        let c = ColumnName {
            qualifier: None,
            name: out.name.clone(),
            token: SrcToken::NONE,
        };
        scope.push(out);
        pairs.push(Expr::Binary {
            lhs: Box::new(x.clone()),
            op,
            rhs: Box::new(Expr::Column(c)),
        });
    }
    let stmt = SelectStatement {
        items: pairs
            .into_iter()
            .map(|expr| SelectItem::Expr { expr, alias: None })
            .collect(),
        ..Default::default()
    };
    super::check(&stmt, &scope, cat, false)
}

/// The subquery's outputs when each item is a column of its own FROM, `*`,
/// a cast or a constant (an untyped one is text there, as in PostgreSQL), typed;
/// `None` otherwise.
fn own_outputs(sub: &SelectStatement, cat: &Catalog) -> Option<Vec<ColumnSchema>> {
    if !sub.unions.is_empty() {
        return None;
    }
    let own = crate::select::from_columns(cat, sub);
    let known = |i: &SelectItem| match i {
        SelectItem::Wildcard => !own.is_empty(),
        SelectItem::Expr {
            expr: Expr::Column(c),
            ..
        } => own.iter().any(|o| o.name.eq_ignore_ascii_case(&c.name)),
        SelectItem::Expr {
            expr: Expr::Literal(_) | Expr::Cast { .. },
            ..
        } => true,
        _ => false,
    };
    if !sub.items.iter().all(known) {
        return None;
    }
    let typing = crate::describe::Typing::Static;
    Some(crate::describe::describe_select_columns(
        sub,
        cat,
        typing,
        &[],
        0,
    ))
}
