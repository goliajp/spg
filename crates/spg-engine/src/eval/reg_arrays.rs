//! 9.2.0 — arrays of reg* values (`regclass[]` and the others): built from
//! their elements, read element by element, and written as text. Measured
//! on PostgreSQL 18.6: `ARRAY[c]` of a regclass column is `regclass[]` and
//! prints `{t3}`, where SPG printed the oid and said `bigint[]`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{RegElem, RegItem, Value};

/// `ARRAY[…]` / `array_agg` of reg* values of one type; `None` otherwise.
pub(crate) fn from_values(vals: &[Value<'static>]) -> Option<Value<'static>> {
    let (elem, ..) = vals.iter().find_map(RegElem::of)?;
    let mut items: Vec<RegItem> = Vec::with_capacity(vals.len());
    for v in vals {
        match RegElem::of(v) {
            Some((e, oid, name)) if e == elem => items.push(Some((oid, name.into()))),
            None if matches!(v, Value::Null) => items.push(None),
            _ => return None,
        }
    }
    Some(Value::RegArray(elem, items))
}

/// The `pos`-th element as a scalar reg* value.
pub(crate) fn element(elem: RegElem, items: &[RegItem], pos: usize) -> Option<Value<'static>> {
    let item = items.get(pos)?;
    Some(
        item.as_ref()
            .map_or(Value::Null, |(oid, name)| elem.value(*oid, name.clone())),
    )
}

/// An array of `elem` from scalar values of that type.
pub(crate) fn rebuild(elem: RegElem, elems: &[Value<'static>]) -> Option<Value<'static>> {
    let mut items: Vec<RegItem> = Vec::with_capacity(elems.len());
    for v in elems {
        match RegElem::of(v) {
            Some((e, oid, name)) if e == elem => items.push(Some((oid, name.into()))),
            None if matches!(v, Value::Null) => items.push(None),
            _ => return None,
        }
    }
    Some(Value::RegArray(elem, items))
}

/// The names the elements read as now.
pub(crate) fn names(elem: RegElem, items: &[RegItem]) -> Vec<Option<String>> {
    items
        .iter()
        .map(|i| {
            i.as_ref()
                .map(|(oid, name)| super::value_to_text(&elem.value(*oid, name.clone())))
        })
        .collect()
}

/// `{a,b,NULL}`, each element by the name it reads as now.
pub(crate) fn text(elem: RegElem, items: &[RegItem]) -> String {
    super::format_text_array(&names(elem, items))
}

/// The oids, for `::oid[]` and comparisons.
pub(crate) fn oids(items: &[RegItem]) -> Vec<Option<i64>> {
    items
        .iter()
        .map(|i| i.as_ref().map(|(oid, _)| *oid))
        .collect()
}

/// The reg* type a cast to `<reg>[]` names.
pub(crate) fn cast_target(target: &spg_sql::ast::CastTarget) -> Option<RegElem> {
    let spg_sql::ast::CastTarget::Named(n) = target else {
        return None;
    };
    let n = n.trim_matches('"').to_ascii_lowercase();
    let base = n.strip_suffix("_array").or_else(|| n.strip_suffix("[]"))?;
    RegElem::from_type_name(base)
}

/// The scalar cast an element of `elem[]` goes through.
pub(crate) fn element_target(elem: RegElem) -> spg_sql::ast::CastTarget {
    use spg_sql::ast::CastTarget;
    match elem {
        RegElem::Class => CastTarget::RegClass,
        RegElem::Type => CastTarget::RegType,
        other => CastTarget::Named(String::from(other.type_name())),
    }
}

/// `v::elem[]`, each element through `scalar` (the element type's own
/// cast, which resolves names and rejects unknown ones as PostgreSQL does).
pub(crate) fn cast(
    elem: RegElem,
    v: Value<'static>,
    mut scalar: impl FnMut(spg_sql::ast::Literal) -> Result<Value<'static>, super::EvalError>,
) -> Result<Value<'static>, super::EvalError> {
    use spg_sql::ast::Literal;
    let literals: Vec<Option<Literal>> = match &v {
        Value::Null => return Ok(Value::Null),
        Value::RegArray(e, _) if *e == elem => return Ok(v),
        Value::Text(s) => crate::conversions::decode_text_array_literal(s)
            .map_err(|e| super::EvalError::TypeMismatch {
                detail: alloc::format!("malformed array literal: \"{s}\" ({e})"),
            })?
            .into_iter()
            .map(|t| t.map(Literal::String))
            .collect(),
        Value::RegArray(_, items) => oids(items)
            .into_iter()
            .map(|o| o.map(Literal::Integer))
            .collect(),
        other => match super::values::array_elements(other) {
            Some(elems) => elems
                .into_iter()
                .map(|e| match e {
                    Value::Null => None,
                    Value::Int(n) => Some(Literal::Integer(i64::from(n))),
                    Value::SmallInt(n) => Some(Literal::Integer(i64::from(n))),
                    Value::BigInt(n) => Some(Literal::Integer(n)),
                    e => Some(Literal::String(super::value_to_text(&e))),
                })
                .collect(),
            None => {
                return Err(super::EvalError::TypeMismatch {
                    detail: alloc::format!("cannot cast to {}", elem.array_type_name()),
                });
            }
        },
    };
    let mut out = Vec::with_capacity(literals.len());
    for lit in literals {
        out.push(match lit {
            None => Value::Null,
            Some(l) => scalar(l)?,
        });
    }
    rebuild(elem, &out).ok_or_else(|| super::EvalError::TypeMismatch {
        detail: alloc::format!("cannot cast to {}", elem.array_type_name()),
    })
}

/// `elem[]::oid[]`, `::bigint[]`, `::int[]` and `::text[]`: the oids, or
/// the names the elements read as now. `None` for any other target.
pub(crate) fn cast_from(
    elem: RegElem,
    items: &[RegItem],
    target: &spg_sql::ast::CastTarget,
) -> Option<Value<'static>> {
    use spg_sql::ast::CastTarget;
    Some(match target {
        CastTarget::TextArray => Value::TextArray(names(elem, items)),
        CastTarget::BigIntArray => Value::BigIntArray(oids(items)),
        CastTarget::IntArray => Value::IntArray(
            oids(items)
                .into_iter()
                .map(|o| o.and_then(|o| i32::try_from(o).ok()))
                .collect(),
        ),
        CastTarget::Named(n) if n.eq_ignore_ascii_case("oid_array") => {
            Value::BigIntArray(oids(items))
        }
        _ => return None,
    })
}

/// `a || b` of reg* arrays of one type, or of such an array and one of its
/// elements; `None` for anything else.
pub(crate) fn concat(l: &Value<'_>, r: &Value<'_>) -> Option<Value<'static>> {
    let one = |v: &Value<'_>| RegElem::of(v).map(|(e, oid, n)| (e, Some((oid, n.into()))));
    let (elem, items) = match (l, r) {
        (Value::RegArray(e, a), Value::RegArray(f, b)) if e == f => {
            (*e, a.iter().chain(b).cloned().collect())
        }
        (Value::RegArray(e, a), v) => {
            let (f, item) = one(v)?;
            (f == *e).then_some(())?;
            (*e, a.iter().cloned().chain([item]).collect())
        }
        (v, Value::RegArray(e, b)) => {
            let (f, item) = one(v)?;
            (f == *e).then_some(())?;
            (*e, [item].into_iter().chain(b.iter().cloned()).collect())
        }
        _ => return None,
    };
    Some(Value::RegArray(elem, items))
}

/// A group key for a reg* value or array: its oid, since the name a value
/// read as is not its identity — except a catalog row SPG numbers 0, which
/// only its name tells apart. `false` for any other value.
pub(crate) fn group_key(v: &Value<'_>, out: &mut String) -> bool {
    use core::fmt::Write;
    let mut one = |oid: i64, name: &str| match oid {
        0 => {
            let _ = write!(out, "n{}\0", name);
        }
        oid => {
            let _ = write!(out, "r{oid}");
        }
    };
    match v {
        Value::RegArray(_, items) => {
            for item in items {
                match item {
                    Some((oid, name)) => one(*oid, name),
                    None => one(-1, ""),
                }
            }
        }
        v => match RegElem::of(v) {
            Some((_, oid, name)) => one(oid, name),
            None => return false,
        },
    }
    out.push('|');
    true
}

/// A cast out of or into a reg* array; `Err` hands any other value back.
pub(crate) fn cast_arm(
    v: Value<'static>,
    target: &spg_sql::ast::CastTarget,
    ctx: &super::EvalContext<'_>,
    mut scalar: impl FnMut(
        spg_sql::ast::Literal,
        &spg_sql::ast::CastTarget,
    ) -> Result<Value<'static>, super::EvalError>,
) -> Result<Result<Value<'static>, super::EvalError>, Value<'static>> {
    use crate::array_shape::LiteralShape::{ExplicitBounds, NestedBraces};
    if let Value::RegArray(e, items) = &v
        && let Some(out) = cast_from(*e, items, target)
    {
        return Ok(Ok(out));
    }
    let Some(elem) = cast_target(target) else {
        return Err(v);
    };
    let to = element_target(elem);
    let mut elements = |v| cast(elem, v, |l| scalar(l, &to));
    let shape = if elem == RegElem::Class
        && !ctx.mysql_dialect
        && !crate::replay_mode::older_release()
        && !crate::replay_mode::stored()
    {
        NestedBraces
    } else {
        ExplicitBounds
    };
    Ok(crate::array_shape::reshape(v, shape, &mut elements).unwrap_or_else(elements))
}

/// `ARRAY[r, 5]` beside a reg* value reads an integer element as that
/// type's oid, as PostgreSQL's implicit cast from an integer does, and an
/// untyped string as a name; `ARRAY[ARRAY[r], ARRAY[5]]` an integer array
/// beside a reg* array. A reg* value of another type is refused.
pub(crate) fn integers_as_reg(
    items: &[spg_sql::ast::Expr],
    vals: &mut [Value<'static>],
    mut scalar: impl FnMut(
        spg_sql::ast::Literal,
        &spg_sql::ast::CastTarget,
    ) -> Result<Value<'static>, super::EvalError>,
) -> Result<(), super::EvalError> {
    use spg_sql::ast::Literal;
    if let Some((elem, ..)) = vals.iter().find_map(RegElem::of) {
        let to = element_target(elem);
        for (v, e) in vals.iter_mut().zip(items) {
            let lit = match &*v {
                Value::Int(n) => Literal::Integer(i64::from(*n)),
                Value::SmallInt(n) => Literal::Integer(i64::from(*n)),
                Value::BigInt(n) => Literal::Integer(*n),
                Value::Text(s) if super::is_unknown_string_literal(e) => {
                    Literal::String(String::from(s.as_ref()))
                }
                v => match RegElem::of(v) {
                    Some((other, ..)) if other != elem => {
                        return Err(super::EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "ARRAY could not convert type {} to {}",
                                other.type_name(),
                                elem.type_name()
                            ),
                        });
                    }
                    _ => continue,
                },
            };
            *v = scalar(lit, &to)?;
        }
    } else if let Some(elem) = vals.iter().find_map(|v| match v {
        Value::RegArray(e, _) => Some(*e),
        _ => None,
    }) {
        let to = element_target(elem);
        for v in vals.iter_mut() {
            if matches!(v, Value::IntArray(_) | Value::BigIntArray(_)) {
                *v = cast(elem, core::mem::replace(v, Value::Null), |l| scalar(l, &to))?;
            }
        }
    }
    Ok(())
}
