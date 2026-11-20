//! The text-typed kinds (jsonpath, refcursor, the snapshots, aclitem and
//! the internals) carry text, which SPG would compare and sort; PostgreSQL
//! 18.6 has no operator for them but aclitem's `=`, so it refuses a
//! comparison, an ORDER BY, and a GROUP BY or DISTINCT before any row.

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{ColumnSchema, DataType, TextKind};

use crate::EngineError;
use crate::eval::EvalError;

fn kind_of(e: &Expr, cols: &[ColumnSchema]) -> Option<TextKind> {
    match super::typed(e, cols)? {
        DataType::TextTyped(kind) => Some(kind),
        _ => None,
    }
}

fn refused(detail: alloc::string::String) -> EngineError {
    EngineError::Eval(EvalError::TypeMismatch { detail })
}

/// A comparison with a text-typed operand.
pub(super) fn comparison(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    cols: &[ColumnSchema],
) -> Result<(), EngineError> {
    let (l, r) = (kind_of(lhs, cols), kind_of(rhs, cols));
    if l.is_none() && r.is_none() {
        return Ok(());
    }
    let name = |e: &Expr, k: Option<TextKind>| match (k, e) {
        (Some(k), _) => k.type_name(),
        (None, Expr::Literal(Literal::String(_))) => "unknown",
        (None, e) => super::typed(e, cols)
            .and_then(crate::eval::pg_typeof_name_for_datatype)
            .unwrap_or("unknown"),
    };
    let (ln, rn) = (name(lhs, l), name(rhs, r));
    let spelled = match op {
        BinOp::Eq | BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom => "=",
        BinOp::NotEq => "<>",
        BinOp::Lt => "<",
        BinOp::LtEq => "<=",
        BinOp::Gt => ">",
        BinOp::GtEq => ">=",
        _ => return Ok(()),
    };
    // aclitem has `=`, and an untyped literal beside it is read as one
    if spelled == "="
        && matches!(
            (ln, rn),
            ("aclitem", "aclitem" | "unknown") | ("unknown", "aclitem")
        )
    {
        return Ok(());
    }
    Err(refused(alloc::format!(
        "operator does not exist: {ln} {spelled} {rn}\nHINT:  No operator matches the given \
         name and argument types. You might need to add explicit type casts."
    )))
}

/// An ORDER BY key of a text-typed kind.
pub(super) fn order_key(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match kind_of(e, cols) {
        Some(k) => Err(refused(alloc::format!(
            "could not identify an ordering operator for type {}\nHINT:  Use an explicit \
             ordering operator or modify the query.",
            k.type_name()
        ))),
        None => Ok(()),
    }
}

/// A GROUP BY or DISTINCT key of a text-typed kind other than aclitem.
pub(super) fn equality_key(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match kind_of(e, cols) {
        Some(k) if k != TextKind::AclItem => Err(refused(alloc::format!(
            "could not identify an equality operator for type {}",
            k.type_name()
        ))),
        _ => Ok(()),
    }
}

/// An error about the operator of `<lhs> op <rhs>`, located at that operator:
/// the last one written before the first column `rhs` names, which tells it
/// from the same operator elsewhere in the statement (`a || ':' || b`).
pub(super) fn at_operator(e: EngineError, rhs: &Expr) -> EngineError {
    let (_, msg) = crate::sqlstate::error_to_wire(&e);
    let Some(op) = msg
        .strip_prefix("operator does not exist: ")
        .or_else(|| msg.strip_prefix("operator is not unique: "))
        .and_then(|r| r.lines().next())
        .and_then(|r| {
            r.split(' ')
                .find(|w| !w.is_empty() && w.chars().all(|c| "+-*/<>=~!@#%^&|`?".contains(c)))
        })
        .map(alloc::string::String::from)
    else {
        return e;
    };
    let mut first = None;
    let mut on_col = |c: &spg_sql::ast::ColumnName| first = first.or(c.token.index());
    crate::expr_analysis::visit_expr_columns_and_subqueries(rhs, &mut on_col, &mut |_| {});
    let Some(before) = first else {
        return e;
    };
    EngineError::Located {
        at: spg_sql::element_position::Element::OperatorBefore { before, op },
        inner: alloc::boxed::Box::new(e),
    }
}
