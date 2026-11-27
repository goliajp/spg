//! The range and multirange constructors (`numrange(1, 2, '[]')`,
//! `nummultirange(r, …)`), for a built-in range type and one a user declares.

use alloc::format;

use spg_storage::Value;

use crate::eval::EvalError;

/// A range of `kind` from its bounds and optional bound flags.
pub(crate) fn range(
    name: &str,
    kind: spg_storage::RangeKind,
    args: &[Value<'_>],
) -> Result<Value<'static>, EvalError> {
    use spg_storage::RangeKind as K;
    let (lower_inc, upper_inc) = match args.get(2) {
        None | Some(Value::Null) => (true, false),
        Some(Value::Text(b)) => match b.as_ref() {
            "[)" => (true, false),
            "[]" => (true, true),
            "()" => (false, false),
            "(]" => (false, true),
            other => {
                return Err(EvalError::TypeMismatch {
                    detail: format!("invalid range bound flags: {other:?}"),
                });
            }
        },
        Some(other) => {
            return Err(EvalError::TypeMismatch {
                detail: format!(
                    "{name}() bounds must be text, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    };
    let coerce = |v: &Value<'_>| -> Result<Option<Value<'static>>, EvalError> {
        Ok(match (kind, v) {
            (_, Value::Null) => None,
            (K::Int4, Value::Int(n)) => Some(Value::Int(*n)),
            (K::Int4, Value::SmallInt(n)) => Some(Value::Int(i32::from(*n))),
            (K::Int4, Value::BigInt(n)) => Some(Value::Int(i32::try_from(*n).map_err(|_| {
                EvalError::TypeMismatch {
                    detail: format!("{name}(): bound out of int4 range: {n}"),
                }
            })?)),
            (K::Int8, Value::Int(n)) => Some(Value::BigInt(i64::from(*n))),
            (K::Int8, Value::SmallInt(n)) => Some(Value::BigInt(i64::from(*n))),
            (K::Int8, Value::BigInt(n)) => Some(Value::BigInt(*n)),
            (K::Num, Value::Numeric { scaled, scale, .. }) => Some(Value::Numeric {
                scaled: *scaled,
                scale: *scale,
                kind: spg_storage::NumericKind::Finite,
            }),
            (K::Num, Value::Int(n)) => Some(Value::Numeric {
                scaled: i128::from(*n),
                scale: 0,
                kind: spg_storage::NumericKind::Finite,
            }),
            (K::Num, Value::SmallInt(n)) => Some(Value::Numeric {
                scaled: i128::from(*n),
                scale: 0,
                kind: spg_storage::NumericKind::Finite,
            }),
            (K::Num, Value::BigInt(n)) => Some(Value::Numeric {
                scaled: i128::from(*n),
                scale: 0,
                kind: spg_storage::NumericKind::Finite,
            }),
            // Float literals (numrange(1.1, 2.2)) route
            // through the range-element text parse so the Numeric scale matches the lexeme.
            (K::Num, Value::Float(f)) => Some(
                crate::conversions::parse_range_element(&alloc::format!("{f}"), kind).ok_or_else(
                    || EvalError::TypeMismatch {
                        detail: format!("{name}(): cannot parse bound {f}"),
                    },
                )?,
            ),
            (K::Date, Value::Date(d)) => Some(Value::Date(*d)),
            (K::Ts | K::TsTz, Value::Timestamp(t)) => Some(Value::Timestamp(*t)),
            (K::Ts | K::TsTz, Value::Date(d)) => Some(Value::Timestamp(
                crate::conversions::date_days_to_micros(*d),
            )),
            // a user's range type takes any value its subtype's input reads
            (K::Sub(s, _), v) if !matches!(v, Value::Text(_)) => Some(
                crate::conversions::coerce_value(v.clone().into_owned(), s.element(), "", 0)
                    .map_err(|_| EvalError::TypeMismatch {
                        detail: format!(
                            "function {name}({}, {}) does not exist",
                            crate::conversions::pg_type_name_for_error_opt(args[0].data_type()),
                            crate::conversions::pg_type_name_for_error_opt(args[1].data_type())
                        ),
                    })?,
            ),
            // Text bounds reuse the range-element parser.
            (_, Value::Text(s)) => Some(
                crate::conversions::parse_range_element(s, kind).ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: format!("{name}(): cannot parse bound {s:?}"),
                    }
                })?,
            ),
            (_, other) => {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}(): bound type {} doesn't match the range",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                });
            }
        })
    };
    let lower = coerce(&args[0])?;
    let upper = coerce(&args[1])?;
    // v7.39 (read01 rangetypes.c) — PG rejects misordered bounds
    // before canonicalization (int4range(5,1) errors, 22000).
    if crate::conversions::range_bounds_misordered(kind, &lower, &upper) {
        return Err(EvalError::TypeMismatch {
            detail: "range lower bound must be less than or equal to \
                     range upper bound"
                .into(),
        });
    }
    // Canonicalize (infinite→exclusive + discrete `[)` fold) via the
    // shared helper so the constructors and the `'…'::int4range`
    // text-input path agree — `int4range(1,3,'[]')` is `[1,4)`.
    let (lower, upper, lower_inc, upper_inc, empty) =
        crate::conversions::canonicalize_range_bounds(kind, lower, upper, lower_inc, upper_inc)
            .ok_or_else(|| EvalError::TypeMismatch {
                detail: format!("{name}(): range bound overflow while canonicalizing"),
            })?;
    if empty {
        return Ok(Value::Range {
            kind,
            lower: None,
            upper: None,
            lower_inc: false,
            upper_inc: false,
            empty: true,
        });
    }
    Ok(Value::Range {
        kind,
        lower: lower.map(alloc::boxed::Box::new),
        upper: upper.map(alloc::boxed::Box::new),
        lower_inc,
        upper_inc,
        empty: false,
    })
}

/// A multirange of `kind` from ranges of that kind.
pub(crate) fn multirange(
    name: &str,
    kind: spg_storage::RangeKind,
    args: &[Value<'_>],
) -> Result<Value<'static>, EvalError> {
    let mut ranges: alloc::vec::Vec<spg_storage::RangeSpan> = alloc::vec::Vec::new();
    for arg in args {
        // a string literal is a range of the multirange's own range type
        let read;
        let arg = match arg {
            Value::Text(t) => {
                let ty = spg_storage::DataType::Range(kind);
                read = crate::conversions::coerce_value(
                    Value::text(alloc::string::String::from(&**t)),
                    ty,
                    "",
                    0,
                )
                .map_err(|e| match e {
                    crate::EngineError::Eval(e) => e,
                    other => EvalError::TypeMismatch {
                        detail: format!("{other}"),
                    },
                })?;
                &read
            }
            other => other,
        };
        match arg {
            Value::Null => return Ok(Value::Null),
            Value::Range {
                kind: rk,
                lower,
                upper,
                lower_inc,
                upper_inc,
                empty,
            } => {
                if *rk != kind {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("{name}(): range kind {rk:?} doesn't match {kind:?}"),
                    });
                }
                if *empty {
                    continue;
                }
                ranges.push(spg_storage::RangeSpan {
                    lower: lower.clone(),
                    upper: upper.clone(),
                    lower_inc: *lower_inc,
                    upper_inc: *upper_inc,
                    empty: false,
                });
            }
            other => {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() arguments must be ranges, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                });
            }
        }
    }
    // PG normalizes multirange members: sort + merge overlapping /
    // adjacent spans + drop empty, so overlapping inputs collapse
    // (`int4range(1,5),int4range(4,8)` → `{[1,8)}`).
    let ranges = crate::eval::binop::normalize_multirange_spans(kind, &ranges);
    Ok(Value::Multirange { kind, ranges })
}

/// The one argument of a call named for the range or multirange type `ty`
/// that PostgreSQL reads as a cast to it: a string, a NULL, or a value of
/// the type already; `None` for a call of the constructor.
pub(crate) fn as_cast(
    ty: spg_storage::DataType,
    args: &[Value<'_>],
) -> Option<Result<Value<'static>, EvalError>> {
    let [v] = args else { return None };
    let same = v.data_type() == Some(ty);
    if !same && !matches!(v, Value::Null | Value::Text(_) | Value::BpChar(_)) {
        return None;
    }
    let v = v.clone().into_owned();
    Some(if same {
        Ok(v)
    } else {
        crate::conversions::coerce_value(v, ty, "", 0).map_err(crate::range_user::eval_error)
    })
}

/// A call of the constructor a user's range or multirange type named `name`
/// has; `None` when the name is no such type.
pub(crate) fn user(
    name: &str,
    args: &[Value<'_>],
    ctx: &crate::eval::EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let cat = ctx.catalog?;
    let key = cat.user_type_key(name)?;
    let (def, multi) = cat.range_type_of(&key)?;
    let kind = crate::ddl::range_type::range_kind(def)?;
    let ty = if multi {
        spg_storage::DataType::Multirange(kind)
    } else {
        spg_storage::DataType::Range(kind)
    };
    if let Some(cast) = as_cast(ty, args) {
        return Some(cast);
    }
    if multi {
        return Some(multirange(name, kind, args));
    }
    if !matches!(args.len(), 2 | 3) {
        let types = args
            .iter()
            .map(|a| crate::conversions::pg_type_name_for_error_opt(a.data_type()));
        let types: alloc::vec::Vec<_> = types.collect();
        return Some(Err(EvalError::TypeMismatch {
            detail: format!(
                "function {name}({}) does not exist{}",
                types.join(", "),
                crate::eval::NO_FUNCTION_HINT
            ),
        }));
    }
    Some(range(name, kind, args))
}
