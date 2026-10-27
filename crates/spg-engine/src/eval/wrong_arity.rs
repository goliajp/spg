//! A call no overload takes for its argument count, named by its
//! arguments' types. The row-time refusal reads them off the values, which
//! cannot tell `bit(3)` from `bit varying`; PostgreSQL names each
//! argument's own type.

use super::{EvalContext, EvalError, is_unknown_string_literal};
use spg_sql::ast::Expr;

/// The refusal of `name` retyped from `args`, when every argument's type
/// is knowable from the expression; `None` otherwise.
pub(super) fn retyped(name: &str, args: &[Expr], ctx: &EvalContext<'_>) -> Option<EvalError> {
    let types = args
        .iter()
        .map(|a| {
            if is_unknown_string_literal(a) {
                return Some(alloc::string::String::from("unknown"));
            }
            let ty = crate::describe::describe_expr(a, ctx.columns)?.ty;
            Some(crate::conversions::pg_type_name_for_error(ty))
        })
        .collect::<Option<alloc::vec::Vec<_>>>()?;
    Some(EvalError::WrongArity {
        name: alloc::string::String::from(name),
        types: types.join(", "),
    })
}
