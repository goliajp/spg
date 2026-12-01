//! A string where one of MySQL's math functions takes a number: MySQL reads
//! its leading number as a double, so `abs('-2.5x')` is 2.5 and `abs('a')` 0,
//! with a truncation warning for what it dropped.

use alloc::vec::Vec;

use spg_storage::Value;

use super::ids;

/// Whether argument `at` of built-in `id` is one MySQL reads as a double.
fn reads_double(id: u16, at: usize) -> bool {
    match id {
        ids::round | ids::truncate => at == 0,
        ids::abs
        | ids::sign
        | ids::ceil
        | ids::ceiling
        | ids::floor
        | ids::sqrt
        | ids::exp
        | ids::ln
        | ids::log
        | ids::log2
        | ids::log10
        | ids::pow
        | ids::power
        | ids::r#mod
        | ids::sin
        | ids::cos
        | ids::tan
        | ids::asin
        | ids::acos
        | ids::atan
        | ids::atan2
        | ids::cot
        | ids::degrees
        | ids::radians => true,
        _ => false,
    }
}

/// In MySQL, the arguments with each string it reads as a double read so;
/// `None` when there is none.
pub(super) fn coerced<'a>(
    mysql: bool,
    id: u16,
    args: &[Value<'a>],
) -> Result<Option<Vec<Value<'a>>>, super::EvalError> {
    if !mysql {
        return Ok(None);
    }
    let mut new_args: Option<Vec<Value<'a>>> = None;
    for (i, arg) in args.iter().enumerate() {
        let Value::Text(s) = arg else {
            continue;
        };
        let v = match id {
            ids::round | ids::truncate if i == 1 => Value::Int(digits(s)),
            _ if reads_double(id, i) => Value::Float(crate::eval::mysql_double_of(s)),
            _ => continue,
        };
        new_args.get_or_insert_with(|| args.to_vec())[i] = v;
    }
    // under a strict sql_mode a write fails on what it dropped
    crate::mysql_truncation::check()?;
    Ok(new_args)
}

/// The digits ROUND or TRUNCATE keep, written as a string: read as an integer.
#[allow(clippy::cast_possible_truncation)]
fn digits(s: &str) -> i32 {
    crate::eval::mysql_double_of(s).round().clamp(-1e9, 1e9) as i32
}
