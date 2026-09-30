//! A call to the function behind a built-in binary operator: PostgreSQL
//! lets any operator's function be called by name, so `int4pl(1, 2)` is
//! `1 + 2`, and an aggregate may name one as its state function.

use super::*;

/// The value of calling `name` when it is a built-in binary operator's
/// function; `None` when it is not one, or when its arguments fit none of
/// the operators it is behind, which the caller reports by signature.
pub(super) fn call(name: &str, args: &[Value<'_>]) -> Result<Option<Value<'static>>, EvalError> {
    let [l, r] = args else {
        return Ok(None);
    };
    let candidates: Vec<(&str, i64, i64, i64)> =
        crate::system_catalog::operator_functions(name).collect();
    // by the type's name: not every type has an oid `pg_type_oid` knows
    let oid = |v: &Value<'_>| {
        let name = crate::conversions::pg_type_name_for_error(v.data_type()?);
        crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
    };
    // one function behind several operators is behind them over the same
    // types, so the first the arguments reach is the one
    let fits =
        |(_, lt, rt, _): &&(&str, i64, i64, i64)| implicit(oid(l), *lt) && implicit(oid(r), *rt);
    let Some(&(symbol, lt, rt, _)) = candidates.iter().find(fits) else {
        return Ok(None);
    };
    let Ok(Expr::Binary { op, .. }) = spg_sql::parser::parse_expression(&format!("$1 {symbol} $2"))
    else {
        return Ok(None);
    };
    let to = |v: &Value<'_>, ty: i64| match crate::conversions::regtype_oid_to_name(ty) {
        Some(name) if oid(v) != Some(ty) => crate::eval::cast::cast_value(
            v.clone().into_owned(),
            spg_sql::ast::CastTarget::Named(String::from(name)),
        ),
        _ => Ok(v.clone().into_owned()),
    };
    crate::eval::binop::apply_binary(op, to(l, lt)?, to(r, rt)?).map(Some)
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
