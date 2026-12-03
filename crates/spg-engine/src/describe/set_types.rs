//! The column types of a set operation, every arm considered.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, DataType, VecEncoding};

use crate::default_text::Arg;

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

/// The result type of the built-in operator `op` that operands of types `l`
/// and `r` reach, where it is a type of its own.
pub(super) fn by_operator(op: spg_sql::ast::BinOp, l: DataType, r: DataType) -> Option<DataType> {
    let known = |t| Arg::Known(crate::system_catalog::pg_type_oid(t));
    operator_answer(op, known(l), known(r))
}

/// [`by_operator`] over operands one of which may be untyped.
pub(super) fn operator_answer(op: spg_sql::ast::BinOp, l: Arg, r: Arg) -> Option<DataType> {
    let sym = crate::user_operators::builtin_named::binary_symbol(op)?;
    let [pl, pr] = crate::default_text::resolve_operator(&sym, l, r)?;
    let res = crate::default_text::operator_result(&sym, pl.into(), pr.into())?;
    (!crate::default_text::polymorphic(res))
        .then(|| crate::conversions::regtype_oid_to_name(res))?
        .and_then(crate::conversions::type_name_to_data_type)
}
