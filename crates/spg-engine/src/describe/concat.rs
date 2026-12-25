//! The type `||` gives, as PostgreSQL resolves the operator: an array with
//! an array on either side, jsonb, bytea, a bit string, tsvector or
//! tsquery with its own kind, and text with a string on either side. An
//! untyped literal takes the other side's type where that side has its own
//! `||`.

use alloc::string::ToString;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{ExprShape, array_element_type, describe_expr_in};

fn own_concat(t: DataType) -> bool {
    matches!(
        t,
        DataType::Jsonb
            | DataType::Bytes
            | DataType::Bit(_)
            | DataType::BitVarying(_)
            | DataType::TsVector
            | DataType::TsQuery
    )
}

fn result(l: Option<DataType>, r: Option<DataType>) -> Option<DataType> {
    let array = |t: Option<DataType>| t.filter(|t| array_element_type(*t).is_some());
    // a string beside an array of strings gives an array of its own type
    match (l, array(r)) {
        (Some(DataType::Text), Some(DataType::VarcharArray)) => return Some(DataType::TextArray),
        (Some(DataType::Varchar(_)), Some(DataType::TextArray)) => {
            return Some(DataType::VarcharArray);
        }
        _ => {}
    }
    if let Some(a) = array(l).or_else(|| array(r)) {
        return Some(a);
    }
    let string = |t| {
        matches!(
            t,
            DataType::Text
                | DataType::Varchar(_)
                | DataType::Char(_)
                | DataType::Name
                | DataType::Char1
        )
    };
    match (l?, r?) {
        (DataType::Jsonb | DataType::Json, DataType::Jsonb | DataType::Json) => {
            Some(DataType::Jsonb)
        }
        (DataType::Bytes, DataType::Bytes) => Some(DataType::Bytes),
        (
            DataType::Bit(_) | DataType::BitVarying(_),
            DataType::Bit(_) | DataType::BitVarying(_),
        ) => Some(DataType::BitVarying(0)),
        (DataType::TsVector, DataType::TsVector) => Some(DataType::TsVector),
        (DataType::TsQuery, DataType::TsQuery) => Some(DataType::TsQuery),
        (a, b) => (string(a) || string(b)).then_some(DataType::Text),
    }
}

/// The shape of `lhs || rhs`.
pub(super) fn shape(
    lhs: &Expr,
    rhs: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<ExprShape> {
    let literal = |e: &Expr| matches!(e, Expr::Literal(Literal::String(_)));
    let ty = |e: &Expr| describe_expr_in(e, cols, cat).map(|s| s.ty);
    let (l, r) = (ty(lhs), ty(rhs));
    let beside = |e: &Expr, own: Option<DataType>, other: Option<DataType>| {
        if literal(e) {
            other.filter(|t| own_concat(*t)).or(Some(DataType::Text))
        } else {
            own
        }
    };
    result(beside(lhs, l, r), beside(rhs, r, l)).map(|ty| ExprShape {
        name: "?column?".to_string(),
        ty,
        nullable: true,
    })
}
