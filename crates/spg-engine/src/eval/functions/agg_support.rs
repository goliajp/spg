//! The functions PostgreSQL's own aggregates are built of, callable and
//! nameable in `CREATE AGGREGATE`: `count`'s counters, the integer sums,
//! the float accumulators over `{N, Sx, Sxx}` and their finals, the
//! integer averages' `{count, sum}` state, and the boolean state functions.

use super::*;

/// The call, or `None` for a name not among these.
pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if let Some(to) = typed_pair(name)
        && args.iter().any(|v| matches!(v, Value::Text(_)))
    {
        // an untyped literal is read as the type the function takes
        let typed: Result<Vec<Value<'static>>, EvalError> = args
            .iter()
            .map(|v| match v {
                Value::Text(_) => {
                    crate::conversions::coerce_value(v.clone().into_owned(), to, "", 0).map_err(
                        |e| EvalError::TypeMismatch {
                            detail: alloc::format!("{e}"),
                        },
                    )
                }
                v => Ok(v.clone().into_owned()),
            })
            .collect();
        return Some(typed.and_then(|t| super::apply_function_dispatch(name, &t, ctx)));
    }
    let strict = !matches!(name, "int2_sum" | "int4_sum");
    let known = matches!(
        name,
        "int8inc_any"
            | "int8dec_any"
            | "int8inc_float8_float8"
            | "int2_sum"
            | "int4_sum"
            | "float8_accum"
            | "float4_accum"
            | "float8_combine"
            | "float8_avg"
            | "float8_var_samp"
            | "float8_var_pop"
            | "float8_stddev_samp"
            | "float8_stddev_pop"
            | "int2_avg_accum"
            | "int4_avg_accum"
            | "int4_avg_combine"
            | "int8_avg"
            | "booland_statefunc"
            | "boolor_statefunc"
    );
    if !known {
        return None;
    }
    let wrong = || EvalError::TypeMismatch {
        detail: alloc::format!(
            "function {name}({}) does not exist{NO_FUNCTION_HINT}",
            arg_type_list(args)
        ),
    };
    let listed = crate::system_catalog::agg_support_procs::FUNCS
        .iter()
        .any(|f| f.1 == name && usize::try_from(f.3).ok() == Some(args.len()));
    if !listed {
        return Some(Err(wrong()));
    }
    if strict && args.iter().any(|v| matches!(v, Value::Null)) {
        return Some(Ok(Value::Null));
    }
    Some((|| match (name, args) {
        ("int8inc_any" | "int8inc_float8_float8", [Value::BigInt(n), ..]) => {
            Ok(Value::BigInt(n.saturating_add(1)))
        }
        ("int8dec_any", [Value::BigInt(n), _]) => Ok(Value::BigInt(n.saturating_sub(1))),
        ("int2_sum" | "int4_sum", [state, v]) => Ok(match (state, as_i64(v)) {
            (_, None) => state.clone().into_owned(),
            (Value::BigInt(s), Some(n)) => Value::BigInt(s.saturating_add(n)),
            (_, Some(n)) => Value::BigInt(n),
        }),
        ("float8_accum" | "float4_accum", [Value::FloatArray(t), v]) => {
            let x = as_f64(v).ok_or_else(wrong)?;
            let [n, sx, sxx] = triple(t)?;
            let (n1, sx1) = (n + 1.0, sx + x);
            let sxx1 = if n > 0.0 {
                let d = x * n1 - sx1;
                sxx + d * d / (n * n1)
            } else {
                0.0
            };
            Ok(floats(&[n1, sx1, sxx1]))
        }
        ("float8_combine", [Value::FloatArray(a), Value::FloatArray(b)]) => {
            let ([n1, sx1, sxx1], [n2, sx2, sxx2]) = (triple(a)?, triple(b)?);
            Ok(floats(&match (n1 == 0.0, n2 == 0.0) {
                (true, _) => [n2, sx2, sxx2],
                (_, true) => [n1, sx1, sxx1],
                _ => {
                    let n = n1 + n2;
                    let d = sx1 / n1 - sx2 / n2;
                    [n, sx1 + sx2, sxx1 + sxx2 + n1 * n2 * d * d / n]
                }
            }))
        }
        (
            "float8_avg" | "float8_var_samp" | "float8_var_pop" | "float8_stddev_samp"
            | "float8_stddev_pop",
            [Value::FloatArray(t)],
        ) => {
            let [n, sx, sxx] = triple(t)?;
            let var = |d: f64| (n >= d + 1.0).then(|| sxx / (n - d));
            Ok(match name {
                "float8_avg" => (n > 0.0).then(|| sx / n),
                "float8_var_samp" => var(1.0),
                "float8_var_pop" => var(0.0),
                "float8_stddev_samp" => var(1.0).map(libm::sqrt),
                _ => var(0.0).map(libm::sqrt),
            }
            .map_or(Value::Null, Value::Float))
        }
        ("int2_avg_accum" | "int4_avg_accum", [Value::BigIntArray(t), v]) => {
            let [count, sum] = pair(t)?;
            Ok(Value::BigIntArray(alloc::vec![
                Some(count + 1),
                Some(sum.saturating_add(as_i64(v).ok_or_else(wrong)?))
            ]))
        }
        // PostgreSQL's combine refuses a call outside an aggregate
        ("int4_avg_combine", _) => Err(EvalError::TypeMismatch {
            detail: String::from("aggregate function called in non-aggregate context"),
        }),
        ("int8_avg", [Value::BigIntArray(t)]) => {
            let [count, sum] = pair(t)?;
            if count == 0 {
                return Ok(Value::Null);
            }
            let numeric = |n: i64| Value::Numeric {
                scaled: i128::from(n),
                scale: 0,
                kind: spg_storage::NumericKind::Finite,
            };
            super::super::binop::apply_binary(
                spg_sql::ast::BinOp::Div,
                numeric(sum),
                numeric(count),
            )
        }
        ("booland_statefunc", [Value::Bool(a), Value::Bool(b)]) => Ok(Value::Bool(*a && *b)),
        ("boolor_statefunc", [Value::Bool(a), Value::Bool(b)]) => Ok(Value::Bool(*a || *b)),
        _ => Err(wrong()),
    })())
}

fn as_i64(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        _ => None,
    }
}

/// A number as the float8 it is implicitly cast to.
fn as_f64(v: &Value<'_>) -> Option<f64> {
    match v {
        Value::Numeric { .. } | Value::NumericBig(_) => crate::eval::value_to_text(v).parse().ok(),
        v => crate::value_to_f64(v),
    }
}

/// The type a per-type larger / smaller function takes.
fn typed_pair(name: &str) -> Option<spg_storage::DataType> {
    use spg_storage::DataType as D;
    let ty = name
        .strip_suffix("_larger")
        .or_else(|| name.strip_suffix("_smaller"))?;
    Some(match ty {
        "date" => D::Date,
        "time" => D::Time,
        "timetz" => D::TimeTz,
        "timestamp" => D::Timestamp,
        "timestamptz" => D::Timestamptz,
        "interval" => D::Interval,
        _ => return None,
    })
}

/// A float accumulator's `{N, Sx, Sxx}`; PostgreSQL's check of its shape.
fn triple(t: &[Option<f64>]) -> Result<[f64; 3], EvalError> {
    match t {
        [Some(n), Some(sx), Some(sxx)] => Ok([*n, *sx, *sxx]),
        _ => Err(EvalError::TypeMismatch {
            detail: String::from("float8_accum: expected 3-element float8 array"),
        }),
    }
}

/// An integer average's `{count, sum}`.
fn pair(t: &[Option<i64>]) -> Result<[i64; 2], EvalError> {
    match t {
        [Some(c), Some(s)] => Ok([*c, *s]),
        _ => Err(EvalError::TypeMismatch {
            detail: String::from("expected 2-element int8 array"),
        }),
    }
}

fn floats(v: &[f64]) -> Value<'static> {
    Value::FloatArray(v.iter().copied().map(Some).collect())
}
