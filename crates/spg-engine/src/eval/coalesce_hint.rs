//! The type an untyped CASE or COALESCE branch is read as: a sibling's
//! cast target, without its modifier.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError, cast, eval_cast_arm, regtype_input};

pub(super) fn widen(
    value: Value<'static>,
    types: &[DataType],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if matches!(value, Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_))
        && crate::describe::sibling_type::regclass_with_integer(types)
    {
        return super::regclass_cast::regclass(&value, ctx)?
            .map_or_else(|| cast::cast_value(value, CastTarget::RegClass), Ok);
    }
    Ok(super::widen_to_common(value, types))
}

/// The COALESCE result-type hint: a sibling branch's non-Text cast
/// target, the first found, as PG's common-type resolution picks it; a
/// user type (an enum's label) through the catalog. A domain's branches
/// resolve to its base type, so its checks do not run.
pub(super) fn cast_to_hint(
    v: Value<'static>,
    target: &CastTarget,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let Value::Text(t) = v else {
        return cast::cast_value(v, target.clone());
    };
    if let (CastTarget::Named(n), Some(cat)) = (target, ctx.catalog)
        && cat
            .user_type_key(n)
            .is_some_and(|k| cat.domain_types().contains_key(&k))
    {
        return Ok(Value::Text(t));
    }
    let lit = Expr::Literal(spg_sql::ast::Literal::String(alloc::string::String::from(
        &*t,
    )));
    eval_cast_arm(&lit, target, row, ctx)
}

/// The type a sibling cast gives an untyped branch: its target without a modifier, as PG
/// resolves the common type (`coalesce(null::numeric(3,1), '2.25')` is 2.25).
pub(super) fn coalesce_type_hint(e: &Expr) -> Option<CastTarget> {
    match e {
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => {
            let bare = match regtype_input::without_typmods(n) {
                _ if crate::eval::cast::interval::typmod(n).is_some() => String::from("interval"),
                // a bare char and bit are one long; the type without a length takes any
                b if b == "char" || b == "character" => String::from("bpchar"),
                b if b == "bit" => String::from("varbit"),
                b => b,
            };
            Some(CastTarget::Named(bare))
        }
        Expr::Cast { target, .. } if !matches!(target, CastTarget::Text) => Some(target.clone()),
        _ => None,
    }
}

/// [`coalesce_type_hint`], or an object identifier: a regclass column or
/// call reads the literal beside it as a relation's name.
pub(super) fn of(e: &Expr, cols: &[spg_storage::ColumnSchema]) -> Option<CastTarget> {
    coalesce_type_hint(e).or_else(|| {
        let named = matches!(e, Expr::Column(_) | Expr::FunctionCall { .. });
        let ty = crate::describe::describe_expr(e, cols)
            .filter(|_| named)?
            .ty;
        crate::reg_columns::reg_cast_target(&ty)
    })
}
