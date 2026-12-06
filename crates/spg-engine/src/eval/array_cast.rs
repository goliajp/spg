//! A cast between arrays of numbers or booleans converts element by
//! element, as PostgreSQL's array coercion does: `ARRAY[1.5, 2.5]::int[]`
//! is `{2,3}`. An `ARRAY[…]` constructor under the cast has the cast
//! applied to each of its elements before they meet, so
//! `ARRAY[1.25::float8, 2.5]::int[]` rounds the numeric `2.5` to 3.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{DataType, Value};

use super::{EvalContext, EvalError, is_unknown_string_literal};

/// An untyped literal passed to array_cat takes its sibling's array type.
pub(super) fn function_arguments(
    name: &str,
    args: &[Expr],
    mut values: Vec<Value<'static>>,
    ctx: &EvalContext<'_>,
) -> Result<Vec<Value<'static>>, EvalError> {
    if ctx.mysql_dialect
        || crate::replay_mode::older_release()
        || !name.eq_ignore_ascii_case("array_cat")
    {
        return Ok(values);
    }
    let [left, right] = args else {
        return Ok(values);
    };
    let (literal, sibling) = match (
        is_unknown_string_literal(left),
        is_unknown_string_literal(right),
    ) {
        (true, false) => (0, 1),
        (false, true) => (1, 0),
        _ => return Ok(values),
    };
    if let Some(ty) = values[sibling]
        .data_type()
        .or_else(|| ctx.describe(&args[sibling]).map(|info| info.ty))
        .filter(|ty| crate::describe::array_element_type(*ty).is_some())
    {
        let value = core::mem::replace(&mut values[literal], Value::Null);
        values[literal] = crate::conversions::coerce_value(value, ty, "", 0)
            .map_err(crate::range_user::eval_error)?;
    }
    Ok(values)
}

/// The element target of an array cast whose elements are numbers or
/// booleans, with its type.
fn element_target(target: &CastTarget) -> Option<(CastTarget, DataType)> {
    let base = match target {
        CastTarget::IntArray => return Some((CastTarget::Int, DataType::Int)),
        CastTarget::BigIntArray => return Some((CastTarget::BigInt, DataType::BigInt)),
        // the parser spells an array target `<type>_array`
        CastTarget::Named(n) => {
            let base = n.trim().strip_suffix("_array")?;
            base.to_ascii_lowercase()
        }
        _ => return None,
    };
    let ty = crate::conversions::type_name_to_data_type(&base)?;
    scalar(ty).then(|| (CastTarget::Named(base), ty))
}

fn scalar(ty: DataType) -> bool {
    ty == DataType::Bool || crate::describe::numeric_rank(ty).is_some()
}

/// `ARRAY[a, b]::t[]` as `ARRAY[a::t, b::t]`.
pub(crate) fn constructor(expr: &Expr, target: &CastTarget) -> Option<Expr> {
    let Expr::Array(items) = expr else {
        return None;
    };
    let (elem, _) = element_target(target)?;
    // a nested ARRAY takes the cast on its own elements (`ARRAY[[1,2]]::bigint[]`)
    fn cast(e: &Expr, elem: &CastTarget) -> Expr {
        match e {
            Expr::Array(inner) => Expr::Array(inner.iter().map(|i| cast(i, elem)).collect()),
            e => Expr::Cast {
                expr: Box::new(e.clone()),
                target: elem.clone(),
            },
        }
    }
    Some(Expr::Array(items.iter().map(|i| cast(i, &elem)).collect()))
}

/// An array of numbers or booleans with its elements converted to the
/// element type `target` names; any other value as it came.
pub(super) fn elementwise(
    v: Value<'static>,
    target: &CastTarget,
    mysql: bool,
) -> Result<Value<'static>, EvalError> {
    let Some((elem, to)) = element_target(target) else {
        return Ok(v);
    };
    let from = v.data_type().and_then(crate::describe::array_element_type);
    if !from.is_some_and(|f| scalar(f) && f != to) {
        return Ok(v);
    }
    let Some(items) = super::values::array_elements(&v) else {
        return Ok(v);
    };
    let items = items
        .into_iter()
        .map(|e| super::cast::cast_value_ref_in(e, &elem, mysql))
        .collect::<Result<alloc::vec::Vec<_>, _>>()?;
    Ok(crate::conversions::array_literal_widen(items))
}
