//! The type an expression has before any row is read, where it is
//! settled without looking at the values.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp as B, CastTarget, Expr, Literal, UnOp};
use spg_storage::{Catalog, DataType};

use super::{Scope, Src, resolved, untyped};

/// The type of `e` when it is settled before any row is read.
pub(super) fn settled(e: &Expr, scope: &Scope<'_>, cat: &Catalog) -> Option<Src> {
    let builtin = |t: Option<DataType>| t.map(Src::Builtin);
    match e {
        Expr::Literal(
            Literal::Integer(_)
            | Literal::Float(_)
            | Literal::Numeric { .. }
            | Literal::NumericBig(_)
            | Literal::Bool(_)
            | Literal::Timestamp { .. }
            | Literal::TimestampTz { .. }
            | Literal::Date { .. },
        ) => builtin(crate::describe::describe_expr_type(e, &[])),
        Expr::Column(c) => {
            let col = scope.column(c.qualifier.as_deref(), &c.name)?;
            match crate::user_type_arrays::column_user_type(cat, col) {
                None => Some(Src::Builtin(col.ty)),
                Some((k, false)) => Some(Src::made(cat, k)),
                Some(_) => None,
            }
        }
        Expr::Array(items) => {
            let types = items
                .iter()
                .filter(|x| !untyped(x))
                .map(|x| match settled(x, scope, cat) {
                    Some(Src::Builtin(t)) => Some(t),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            builtin(crate::user_type_arrays::array_of(resolved(&types)?))
        }
        Expr::FunctionCall { .. } => {
            let cols = match scope.tables.as_slice() {
                [(_, cols)] => cols,
                _ => &[][..],
            };
            builtin(crate::describe::describe_expr_in(e, cols, Some(cat)).map(|s| s.ty))
        }
        Expr::Cast { target, .. } => {
            if let CastTarget::Named(n) = target
                && let Some((k, array)) = crate::user_type_arrays::resolve_type_name(cat, n)
            {
                return (!array).then(|| Src::made(cat, &k));
            }
            builtin(crate::describe::describe_expr_type(e, &[]))
        }
        // an operator whose result type does not depend on its operands
        Expr::Binary { op, .. } => match op {
            B::Eq | B::NotEq | B::Lt | B::LtEq | B::Gt | B::GtEq | B::And | B::Or => {
                builtin(Some(DataType::Bool))
            }
            B::JsonGetText | B::JsonGetPathText => builtin(Some(DataType::Text)),
            // a concatenation with a string on one side is text, with an
            // array an array
            B::Concat => {
                let cols = match scope.tables.as_slice() {
                    [(_, cols)] => cols,
                    _ => &[][..],
                };
                let ty = crate::describe::describe_expr_in(e, cols, Some(cat)).map(|s| s.ty);
                builtin(ty.filter(|t| {
                    *t == DataType::Text || crate::describe::array_element_type(*t).is_some()
                }))
            }
            _ => None,
        },
        Expr::Unary { op: UnOp::Not, .. } => builtin(Some(DataType::Bool)),
        _ => None,
    }
}
