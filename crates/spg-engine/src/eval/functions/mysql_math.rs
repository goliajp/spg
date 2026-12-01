//! MySQL's math functions at the edges of their domains, as MySQL 9.7
//! answers them. `log(x)` is the natural logarithm and `log(b, x)` the
//! logarithm to base b; a logarithm of what has none (`log(0)`, `log(1, 8)`)
//! is NULL with warning 3020, and the error in a strict write. `sqrt` of a
//! negative and `acos` or `asin` past 1 are NULL. A result past what a
//! DOUBLE holds (`exp(1000)`, `pow(0, -1)`, `cot(0)`) is error 1690. Computed
//! as the built-ins compute them, so both dialects answer alike.

use alloc::string::String;

use spg_storage::Value;

use super::{EvalError, ids};

/// The result of built-in `id` over `args` in a MySQL session, when MySQL
/// answers it otherwise than the built-in does; `None` to run the built-in.
pub(super) fn apply(
    id: u16,
    name: &str,
    args: &[Value<'_>],
) -> Option<Result<Value<'static>, EvalError>> {
    let math = matches!(
        id,
        ids::ln
            | ids::log
            | ids::log2
            | ids::log10
            | ids::sqrt
            | ids::acos
            | ids::asin
            | ids::exp
            | ids::pow
            | ids::power
            | ids::cot
    );
    if !math || args.is_empty() || args.len() > 2 || args.iter().any(Value::is_null) {
        return None;
    }
    let x: alloc::vec::Vec<f64> = args
        .iter()
        .map(super::value_to_f64)
        .collect::<Option<_>>()?;
    let float = |r: f64| Some(Ok(Value::Float(r)));
    match (id, x.as_slice()) {
        (ids::ln | ids::log | ids::log2 | ids::log10, &[v]) if v <= 0.0 => no_logarithm(),
        (ids::ln | ids::log, &[v]) => float(super::f64_ln(v)),
        (ids::log, &[b, v]) if b <= 0.0 || b == 1.0 || v <= 0.0 => no_logarithm(),
        (ids::log, &[b, v]) => float(super::f64_ln(v) / super::f64_ln(b)),
        (ids::sqrt, &[v]) if v < 0.0 => Some(Ok(Value::Null)),
        (ids::acos | ids::asin, &[v]) if !(-1.0..=1.0).contains(&v) => Some(Ok(Value::Null)),
        (ids::exp, &[v]) => finite(super::f64_exp(v), name, args),
        (ids::pow | ids::power, &[b, e]) => finite(crate::eval::math::f64_pow(b, e), name, args),
        (ids::cot, &[v]) => finite(1.0 / libm::tan(v), name, args),
        _ => None,
    }
}

/// A logarithm of what has none: NULL, warning 3020.
fn no_logarithm() -> Option<Result<Value<'static>, EvalError>> {
    let say = String::from("Invalid argument for logarithm");
    crate::mysql_truncation::note_coded(3020, "2201E", say);
    if let Err(e) = crate::mysql_truncation::check() {
        return Some(Err(e));
    }
    Some(Ok(Value::Null))
}

/// `r`, or MySQL's 1690 when it is past what a DOUBLE holds.
fn finite(r: f64, name: &str, args: &[Value<'_>]) -> Option<Result<Value<'static>, EvalError>> {
    if r.is_finite() {
        return Some(Ok(Value::Float(r)));
    }
    // MySQL writes the call as it reads it: `pow(-(8),0.5)`
    let shown: alloc::vec::Vec<String> = args
        .iter()
        .map(|v| {
            let t = crate::eval::value_to_text(v);
            match t.strip_prefix('-') {
                Some(n) => alloc::format!("-({n})"),
                None => t,
            }
        })
        .collect();
    let called = if name.eq_ignore_ascii_case("power") {
        "pow"
    } else {
        name
    };
    Some(Err(EvalError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("22003"),
        message: alloc::format!(
            "DOUBLE value is out of range in '{called}({})'",
            shown.join(",")
        ),
    }))
}
