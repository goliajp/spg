//! A call to the function behind a built-in operator: PostgreSQL lets any
//! operator's function be called by name, so `int4pl(1, 2)` is `1 + 2` and
//! `int4um(5)` is `- 5`, and an aggregate may name one as its state function.

use super::*;

/// The value of calling `name` when it is a built-in operator's function;
/// `None` when it is not one, or when its arguments fit none of the
/// operators it is behind, which the caller reports by signature.
pub(super) fn call(name: &str, args: &[Value<'_>]) -> Result<Option<Value<'static>>, EvalError> {
    let (l, r) = match args {
        [l, r] => (l, r),
        [v] => return prefix(name, v),
        _ => return Ok(None),
    };
    let candidates: Vec<(&str, i64, i64, i64)> =
        crate::system_catalog::operator_functions(name).collect();
    // one function behind several operators is behind them over the same
    // types, so the first the arguments reach is the one
    let fits = |(_, lt, rt, _): &&(&str, i64, i64, i64)| {
        implicit(type_oid(l), *lt) && implicit(type_oid(r), *rt)
    };
    let Some(&(symbol, lt, rt, _)) = candidates.iter().find(fits) else {
        return Ok(None);
    };
    let Ok(Expr::Binary { op, .. }) = spg_sql::parser::parse_expression(&format!("$1 {symbol} $2"))
    else {
        return Ok(None);
    };
    crate::eval::binop::apply_binary(op, to_type(l, lt)?, to_type(r, rt)?).map(Some)
}

/// A prefix operator's function: the operator applied to the argument.
fn prefix(name: &str, v: &Value<'_>) -> Result<Option<Value<'static>>, EvalError> {
    let fits = |(_, ty): &(&str, i64)| implicit(type_oid(v), *ty);
    let Some((symbol, ty)) = crate::system_catalog::prefix_operator_functions(name).find(fits)
    else {
        return Ok(None);
    };
    let Ok(expr) = spg_sql::parser::parse_expression(&format!("{symbol} $1")) else {
        return Ok(None);
    };
    let operand = [to_type(v, ty)?];
    let mut ctx = EvalContext::new(&[], None);
    ctx.params = &operand;
    crate::eval::eval_expr(&expr, &Row::new(Vec::new()), &ctx).map(Some)
}

/// A value's type as PostgreSQL numbers it, by the type's name: not every
/// type has an oid `pg_type_oid` knows.
fn type_oid(v: &Value<'_>) -> Option<i64> {
    let name = crate::conversions::pg_type_name_for_error(v.data_type()?);
    crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
}

/// `v` as type `ty`, which [`implicit`] said it reaches.
fn to_type(v: &Value<'_>, ty: i64) -> Result<Value<'static>, EvalError> {
    match crate::conversions::regtype_oid_to_name(ty) {
        Some(name) if type_oid(v) != Some(ty) => crate::eval::cast::cast_value(
            v.clone().into_owned(),
            spg_sql::ast::CastTarget::Named(String::from(name)),
        ),
        _ => Ok(v.clone().into_owned()),
    }
}

/// Whether a value of type `from` (none: a NULL or an untyped literal)
/// reaches an argument of type `to` without a written cast: the same type,
/// a string literal, or a number widening along PostgreSQL's numeric order.
fn implicit(from: Option<i64>, to: i64) -> bool {
    const WIDENING: [i64; 6] = [21, 23, 20, 1700, 700, 701];
    let rank = |t: i64| WIDENING.iter().position(|w| *w == t);
    match from {
        None | Some(25) => true,
        Some(from) if from == to => true,
        Some(from) => matches!((rank(from), rank(to)), (Some(a), Some(b)) if a < b),
    }
}
