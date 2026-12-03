//! An operator over a geometric type answers a type of its own, not its
//! left operand's: `point <-> point` a double precision, `box && box` a
//! boolean, `lseg # lseg` a point.

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::describe_expr_in;
use crate::default_text::Arg;

const fn is_geometric(t: DataType) -> bool {
    matches!(
        t,
        DataType::Point
            | DataType::Lseg
            | DataType::Path
            | DataType::PgBox
            | DataType::Polygon
            | DataType::Line
            | DataType::Circle
    )
}

/// A parameter or an untyped literal, which takes the type an operator gives it.
pub(super) fn untyped(e: &Expr) -> bool {
    matches!(e, Expr::Placeholder(_)) || crate::eval::is_unknown_string_literal(e)
}

/// The type of `lhs op rhs`, `lhs` described as `left`, where either side is
/// geometric; an untyped side is read as the operator it reaches takes it.
/// The right side is described only then, so a long chain stays linear.
pub(super) fn answer(
    op: BinOp,
    (lhs, left): (&Expr, DataType),
    rhs: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<DataType> {
    use BinOp::{Add, Div, Mul, Sub};
    // the arithmetic operators are resolved where every type's are
    if matches!(op, Add | Sub | Mul | Div) || !(untyped(lhs) || is_geometric(left)) {
        return None;
    }
    let side = |e: &Expr, t: DataType| {
        if untyped(e) {
            Arg::Unknown
        } else {
            Arg::Known(crate::system_catalog::pg_type_oid(t))
        }
    };
    let right = describe_expr_in(rhs, cols, cat)?.ty;
    if !is_geometric(left) && !is_geometric(right) {
        return None;
    }
    super::set_types::operator_answer(op, side(lhs, left), side(rhs, right))
}
