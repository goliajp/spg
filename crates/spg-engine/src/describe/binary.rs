//! The shape of a binary operator: a comparison or a predicate is boolean,
//! anything else is of a type its operands give, each typed once.

use alloc::string::ToString;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{ExprShape, bits, concat, describe_expr_in, distances, geometric, set_types};

pub(super) fn shape(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<ExprShape> {
    use BinOp as B;
    let ty = match op {
        B::Eq
        | B::NotEq
        | B::Lt
        | B::LtEq
        | B::Gt
        | B::GtEq
        | B::And
        | B::Or
        | B::JsonContains
        | B::TsMatch
        | B::JsonContainedBy
        | B::JsonPathExists
        | B::JsonKeyExists
        | B::JsonKeysAny
        | B::JsonKeysAll => DataType::Bool,
        // the JSON operators that answer text, not the left operand's type
        B::JsonGetText | B::JsonGetPathText => DataType::Text,
        B::Concat => return concat::shape(lhs, rhs, cols, cat),
        _ => by_operands(lhs, op, rhs, cols, cat)?,
    };
    Some(ExprShape {
        name: "?column?".to_string(),
        ty,
        nullable: true,
    })
}

fn by_operands(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<DataType> {
    use BinOp as B;
    let typed = |e: &Expr| describe_expr_in(e, cols, cat).map(|s| s.ty);
    let arithmetic = matches!(op, B::Add | B::Sub | B::Mul | B::Div | B::Mod);
    // a parameter or an untyped literal takes the other operand's type
    let open = geometric::untyped;
    let from_right = arithmetic && open(lhs);
    let first = typed(if from_right { rhs } else { lhs })?;
    match op {
        // hstore's `->`: a value, or an array of them
        B::JsonGet if first == DataType::Hstore => {
            let many =
                typed(rhs).is_some_and(|t| crate::conversions::array_element_type(t).is_some());
            return Some(if many {
                DataType::TextArray
            } else {
                DataType::Text
            });
        }
        B::L2Distance | B::InnerProduct | B::CosineDistance if distances::over(first) => {
            return Some(DataType::Float);
        }
        _ => {}
    }
    // the right operand's type, where it has been asked for
    let right = if from_right {
        Some(Some(first))
    } else {
        (arithmetic && !open(rhs)).then(|| typed(rhs))
    };
    let ty = match right.flatten().filter(|_| !open(rhs)) {
        // the type the operator answers, else the wider operand's
        Some(r) => {
            set_types::by_operator(op, first, r).unwrap_or_else(|| set_types::wider(first, r))
        }
        None => first,
    };
    // an operator's vector answers no declared dimension
    let right = || right.unwrap_or_else(|| typed(rhs));
    geometric::answer(op, (lhs, ty), rhs, right)
        .or_else(|| bits::binary(&op, ty))
        .or(Some(crate::eval::binop::vectors::any_dimension(ty)))
}
