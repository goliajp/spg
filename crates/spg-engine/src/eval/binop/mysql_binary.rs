//! A binary operator under the MySQL dialect: its date arithmetic, its
//! division (a DECIMAL or a DOUBLE, and by zero as `mysql_div_zero` says),
//! its unsigned bitwise operators, then the shared rules.

use spg_sql::ast::BinOp;
use spg_storage::Value;

use super::{apply_binary, mysql_date_plus_interval};
use crate::eval::EvalError;

#[inline(never)]
pub(super) fn mysql_binary(
    op: BinOp,
    l: Value<'static>,
    r: Value<'static>,
) -> Result<Value<'static>, EvalError> {
    // Date ± date-granular interval keeps a DATE — checked on the ORIGINAL
    // operands, before the operand-reading pair lifts a bare date string to a midnight timestamp.
    if let Some(v) = mysql_date_plus_interval(op, &l, &r) {
        return Ok(v);
    }
    // v7.39 (round 393) — a STRING operand makes `/` a DOUBLE (`'10'/'4'`
    // is 2.5, not the DECIMAL 2.5000 that `10/4` is), checked on the
    // ORIGINAL operands before the reading pair lifts a string to a number.
    let div_text_operand =
        matches!(op, BinOp::Div) && (matches!(l, Value::Text(_)) || matches!(r, Value::Text(_)));
    let (l, r) = super::super::mysql_operand_reading_pair(op, l, r);
    crate::mysql_truncation::check()?;
    let (l, r) = super::super::mysql_operands::mysql_wide_integers(op, l, r);
    // a NULL dividend is NULL without a warning
    if matches!(op, BinOp::Div | BinOp::IntDiv | BinOp::Mod)
        && !l.is_null()
        && super::super::value_is_zero(&r)
    {
        return crate::mysql_div_zero::answer();
    }
    if let Some(v) = crate::aggregate::mysql_avg::arithmetic(op, &l, &r) {
        return Ok(v);
    }
    if let Some(v) = super::super::mysql_true_division(op, &l, &r, div_text_operand) {
        return Ok(v);
    }
    // v7.39 (round 383) — `& | ^ << >>` are UNSIGNED 64-bit here, and
    // `^` reaches this path as BitXor (the parser maps `^` to XOR under
    // the MySQL dialect, not PG's `power`).
    if let Some(v) = super::super::mysql_bitwise(op, &l, &r) {
        return Ok(v);
    }
    apply_binary(op, l, r)
}
