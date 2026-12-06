use alloc::string::{String, ToString};

use spg_storage::Value;

use super::{EvalError, arg_type_list};

pub(super) fn format_number(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let decimals = match &args[1] {
        Value::Null => return Ok(Value::Null),
        Value::SmallInt(n) => i64::from(*n),
        Value::Int(n) => i64::from(*n),
        Value::BigInt(n) => *n,
        other => {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "format() decimals must be integer, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    }
    .clamp(0, 30) as u16;

    let rounded = match &args[0] {
        Value::Float(n) => fixed_double(*n, decimals),
        Value::Real(n) => fixed_double(f64::from(*n), decimals),
        value => crate::eval::binop::value_to_bignum(value)
            .ok_or_else(|| EvalError::WrongArity {
                name: String::from("format"),
                types: arg_type_list(args),
            })?
            .round_to(decimals)
            .to_decimal_str(),
    };
    Ok(Value::text(group_digits(&rounded)))
}

fn fixed_double(n: f64, decimals: u16) -> String {
    let factor = libm::pow(10.0, f64::from(decimals));
    let rounded = crate::eval::math::f64_round_half_away(n * factor);
    let sign = if rounded < 0.0 { "-" } else { "" };
    let width = usize::from(decimals) + 1;
    let mut digits = alloc::format!("{:0width$.0}", rounded.abs());
    if decimals != 0 {
        digits.insert(digits.len() - usize::from(decimals), '.');
    }
    alloc::format!("{sign}{digits}")
}

fn group_digits(number: &str) -> String {
    let (sign, body) = number
        .strip_prefix('-')
        .map_or(("", number), |rest| ("-", rest));
    let (integer, fraction) = body.split_once('.').map_or((body, ""), |(i, f)| (i, f));
    let mut out = sign.to_string();
    for (i, digit) in integer.chars().enumerate() {
        if i > 0 && (integer.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}
