//! Refusals PostgreSQL makes from the declared types of an expression's
//! operands, before any row is read: a `COLLATE` on a type that takes no
//! collation, and `||` between `"char"` and another string type. Both
//! were raised per row or not at all, so over an empty table SPG answered
//! where PostgreSQL 18.6 refuses, and a `name` operand was named `text`.

use spg_sql::ast::{BinOp, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, DataType};

use crate::EngineError;
use crate::eval::EvalError;

/// Check every expression of `stmt` at its own level against `cols`. A
/// subquery is not entered: its names resolve in its own scope, and
/// reading them against the outer one could refuse a valid statement.
pub(crate) fn check(stmt: &SelectStatement, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let clauses = stmt
        .where_
        .iter()
        .chain(&stmt.having)
        .chain(stmt.group_by.iter().flatten())
        .chain(stmt.order_by.iter().map(|o| &o.expr));
    for e in items.chain(clauses) {
        visit(e, cols)?;
    }
    // an ORDER BY key carries its COLLATE beside the expression
    for o in stmt.order_by.iter().filter(|o| o.collation.is_some()) {
        collatable(&o.expr, cols)?;
    }
    Ok(())
}

fn collatable(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match typed(e, cols) {
        Some(t) if !crate::collate::is_collatable(&t) => Err(crate::collate::not_collatable_error(
            crate::eval::pg_typeof_name_for_datatype(t).unwrap_or("unknown"),
        )),
        _ => Ok(()),
    }
}

/// Only the nodes named here are walked; anything else is left alone,
/// so a node this walk does not know can never be refused.
fn visit(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match e {
        Expr::Collate { expr, .. } => {
            collatable(expr, cols)?;
            visit(expr, cols)
        }
        Expr::Binary { lhs, op, rhs } => {
            if matches!(op, BinOp::Concat) {
                char_concat(lhs, rhs, cols)?;
            }
            visit(lhs, cols)?;
            visit(rhs, cols)
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            visit(expr, cols)
        }
        Expr::FunctionCall { args, .. } => args.iter().try_for_each(|a| visit(a, cols)),
        _ => Ok(()),
    }
}

/// The declared type of `e`; an untyped string literal has none yet.
fn typed(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    if matches!(e, Expr::Literal(Literal::String(_))) {
        return None;
    }
    crate::describe::describe_expr_type(e, cols)
}

/// `"char" || <string>` matches both `anynonarray || text` and
/// `text || anynonarray`, so PostgreSQL cannot choose. A non-string other
/// side satisfies only one of them and is answered.
fn char_concat(lhs: &Expr, rhs: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let side = |e: &Expr| -> Option<&'static str> {
        if matches!(e, Expr::Literal(Literal::String(_))) {
            return Some("unknown");
        }
        match typed(e, cols)? {
            DataType::Char1 => Some("\"char\""),
            DataType::Text => Some("text"),
            DataType::Varchar(_) => Some("character varying"),
            DataType::Char(_) => Some("character"),
            DataType::Name => Some("name"),
            _ => None,
        }
    };
    let (Some(l), Some(r)) = (side(lhs), side(rhs)) else {
        return Ok(());
    };
    if l != "\"char\"" && r != "\"char\"" {
        return Ok(());
    }
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator is not unique: {l} || {r}\nHINT:  Could not choose a best candidate \
             operator. You might need to add explicit type casts."
        ),
    }))
}
