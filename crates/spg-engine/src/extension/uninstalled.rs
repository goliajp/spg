//! A call to a function an extension supplies, made while the extension is
//! not installed.

/// The refusal of a call to a function an extension supplies while that
/// extension is not installed, which PostgreSQL has no function for: its
/// argument types as the call is resolved, a composite named by its cast,
/// a literal not yet typed `unknown`. A literal's input runs then, an
/// expression only once the call runs, so `akeys(1 / 0)` divides nothing.
pub(crate) fn uninstalled_call(
    name: &str,
    args: &[spg_sql::ast::Expr],
    row: &spg_storage::Row<'static>,
    ctx: &crate::eval::EvalContext<'_>,
) -> Option<crate::eval::EvalError> {
    use crate::eval::{EvalError, is_unknown_string_literal as untyped};
    use spg_sql::ast::{CastTarget, Expr, Literal};
    let ext = super::supplying_extension(name)?;
    if ctx
        .catalog
        .is_some_and(|c| c.extensions().keys().any(|k| k.eq_ignore_ascii_case(ext)))
    {
        return None;
    }
    let run = |a: &Expr| {
        let v = crate::eval::eval_expr(a, row, ctx)?;
        Ok(crate::eval::functions::arg_type_list(&[v]))
    };
    let ty = |a: &Expr| -> Result<alloc::string::String, EvalError> {
        match a {
            a if untyped(a) || matches!(a, Expr::Literal(Literal::Null)) => Ok("unknown".into()),
            Expr::Cast {
                target: CastTarget::Named(n),
                ..
            } => Ok(crate::qualify::user_object_name(n, false)),
            Expr::Cast { expr, .. } if untyped(expr) => run(a),
            a => crate::describe::describe_expr_type(a, ctx.columns).map_or_else(
                || run(a),
                |t| Ok(crate::conversions::pg_type_name_for_error(t)),
            ),
        }
    };
    let types: alloc::vec::Vec<_> = match args.iter().map(ty).collect::<Result<_, _>>() {
        Ok(types) => types,
        Err(e) => return Some(e),
    };
    Some(EvalError::TypeMismatch {
        detail: alloc::format!(
            "function {name}({}) does not exist{}",
            types.join(", "),
            crate::eval::NO_FUNCTION_HINT
        ),
    })
}
