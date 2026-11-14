//! A built-in operator that PostgreSQL 18.6 reaches over a date or a time
//! only by converting an operand: `date - timestamp` is `timestamp -
//! timestamp`, `time * 2` is `interval * double precision`, `time <
//! timetz` compares two timetz. The evaluator's own arms take the operand
//! types as they are; where none does, the operands are converted as the
//! operator's resolution converts them and evaluated again.

use spg_sql::ast::BinOp;
use spg_storage::Value;

use crate::default_text::{Arg, pick_operator};
use crate::eval::EvalError;

/// Whether `l op r` may need a conversion the evaluator does not make.
pub(super) fn may_convert(l: &Value<'_>, r: &Value<'_>) -> bool {
    let temporal =
        |v: &Value<'_>| matches!(v, Value::Date(_) | Value::Time(_) | Value::TimeTz { .. });
    temporal(l) || temporal(r)
}

/// `l op r` with its operands converted to the operator it reaches, or
/// `refused` where it reaches none that converts them.
pub(super) fn converted(
    op: BinOp,
    l: Value<'static>,
    r: Value<'static>,
    refused: EvalError,
) -> Result<Value<'static>, EvalError> {
    let sym = crate::user_operators::builtin_named::binary_symbol(op);
    let (Some(sym), Some(lt), Some(rt)) = (sym, type_of(&l), type_of(&r)) else {
        return Err(refused);
    };
    let Ok([lp, rp]) = pick_operator(&sym, Arg::Known(lt), Arg::Known(rt)) else {
        return Err(refused);
    };
    let (lp, rp) = (i64::from(lp), i64::from(rp));
    if !converts(lt, lp) && !converts(rt, rp) {
        return Err(refused);
    }
    let l = to(l, lt, lp)?;
    let r = to(r, rt, rp)?;
    super::apply_native(op, l, r)
}

/// A value's built-in type, for the kinds an operator over a date or a
/// time meets.
fn type_of(v: &Value<'_>) -> Option<i64> {
    Some(match v {
        Value::Date(_) => 1082,
        Value::Time(_) => 1083,
        Value::TimeTz { .. } => 1266,
        Value::Timestamp(_) => 1114,
        Value::Interval { .. } => 1186,
        Value::SmallInt(_) => 21,
        Value::Int(_) => 23,
        Value::BigInt(_) => 20,
        Value::Real(_) => 700,
        Value::Float(_) => 701,
        Value::Numeric { .. } => 1700,
        _ => return None,
    })
}

/// Whether a value of type `t` takes another type to reach parameter `p`;
/// one number reaches another as the evaluator computes it.
fn converts(t: i64, p: i64) -> bool {
    let number = |t: i64| matches!(t, 20 | 21 | 23 | 700 | 701 | 1700);
    t != p && !(number(t) && number(p))
}

fn to(v: Value<'static>, t: i64, p: i64) -> Result<Value<'static>, EvalError> {
    if !converts(t, p) {
        return Ok(v);
    }
    let target = crate::conversions::regtype_oid_to_name(p).and_then(crate::bind_params::target_of);
    match target {
        Some(target) => crate::eval::cast::cast_value(v, target),
        None => Ok(v),
    }
}
