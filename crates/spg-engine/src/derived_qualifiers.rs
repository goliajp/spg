//! A statement whose FROM holds a derived table (a subquery, `VALUES`, a
//! function) still refuses a qualifier that names none of its FROM items.
//! The column check that reads the catalog cannot see such an item's
//! columns, and the row-time lookup falls back to the bare column name, so
//! `… FROM (SELECT * FROM lj) x WHERE lj.id = 1` read `x.id`.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::EngineError;
use crate::eval::EvalError;

pub(crate) fn check(stmt: &SelectStatement) -> Result<(), EngineError> {
    let Some(from) = &stmt.from else {
        return Ok(());
    };
    let mut names: Vec<&str> = Vec::new();
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        match &t.alias {
            Some(a) => names.push(a),
            None if t.names_a_relation() => {
                names.push(&t.name);
                names.push(spg_sql::namespace::bare_of(&t.name));
            }
            // an item named by something this walk does not know
            None => return Ok(()),
        }
    }
    let mut exprs: Vec<&Expr> = stmt
        .items
        .iter()
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(stmt.where_.iter().chain(&stmt.having));
    exprs.extend(stmt.group_by.iter().flatten());
    exprs.extend(stmt.order_by.iter().map(|o| &o.expr));
    exprs.extend(from.joins.iter().filter_map(|j| j.on.as_ref()));
    let mut refs = Vec::new();
    for e in exprs {
        crate::select::collect_plain_column_refs(e, &mut refs);
    }
    match refs
        .into_iter()
        .find(|c| c.qualifier.as_deref().is_some_and(|q| !names.contains(&q)))
    {
        Some(c) => Err(EngineError::Eval(EvalError::UnknownQualifier {
            qualifier: c.qualifier.unwrap_or_default(),
            column: c.name,
            token: c.token,
        })),
        None => Ok(()),
    }
}
