//! The column types of a set operation, every arm considered.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, DataType, VecEncoding};

/// `out`, the first arm's columns, typed across the arms `rest` describes
/// to: a bare NULL takes the type of the arms that have one, and numbers
/// widen to the widest. `None` when an arm's width differs, which fails at
/// execution.
pub(super) fn unify<'a>(
    first: &SelectStatement,
    mut out: Vec<ColumnSchema>,
    rest: impl Iterator<Item = (Vec<ColumnSchema>, &'a SelectStatement)>,
) -> Option<Vec<ColumnSchema>> {
    let null = |s: &SelectStatement, i: usize| {
        matches!(
            s.items.get(i),
            Some(SelectItem::Expr {
                expr: Expr::Literal(Literal::Null),
                ..
            })
        )
    };
    let mut untyped: Vec<bool> = (0..out.len()).map(|i| null(first, i)).collect();
    for (cols, arm) in rest {
        if cols.len() != out.len() {
            return None;
        }
        for (i, c) in cols.iter().enumerate() {
            if null(arm, i) {
                continue;
            }
            out[i].ty = if untyped[i] {
                c.ty
            } else {
                wider(out[i].ty, c.ty)
            };
            untyped[i] = false;
        }
    }
    Some(out)
}

/// The wider of two number types, or a halfvec over a vector (a vector
/// becomes one implicitly, not back), else the first.
pub(super) fn wider(a: DataType, b: DataType) -> DataType {
    let rank = |t: DataType| match t {
        DataType::SmallInt => Some(0),
        DataType::Int => Some(1),
        DataType::BigInt => Some(2),
        DataType::Numeric { .. } => Some(3),
        DataType::Real => Some(4),
        DataType::Float => Some(5),
        _ => None,
    };
    match (rank(a), rank(b)) {
        (Some(x), Some(y)) if y > x => b,
        _ if matches!(
            (a, b),
            (
                DataType::Vector { .. },
                DataType::Vector {
                    encoding: VecEncoding::F16,
                    ..
                }
            )
        ) =>
        {
            b
        }
        _ => a,
    }
}
