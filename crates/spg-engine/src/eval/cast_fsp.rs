//! The fractional-seconds digits a cast to a temporal type gives its result.

use spg_sql::ast::CastTarget;

/// What a cast leaves of its operand's fractional digits.
pub(crate) enum CastFsp {
    /// the digits it declares, as in `CAST(x AS DATETIME(3))`, which the
    /// parser carries in the `Named` spelling
    Declared(u8),
    /// a bare TIME or DATETIME keeps none of the operand's
    /// (`CAST(TIME '05:06:07.5' AS TIME)` is 05:06:08 in MySQL 9.7)
    Bare,
    /// the operand's digits pass through
    Operand,
}

pub(crate) fn cast_target_fsp(target: &CastTarget) -> CastFsp {
    let name = match target {
        CastTarget::Timestamp => return CastFsp::Bare,
        CastTarget::Named(n) => n.to_ascii_lowercase(),
        _ => return CastFsp::Operand,
    };
    let temporal = |b: &str| {
        matches!(b.trim(), "timestamp" | "timestamptz" | "datetime" | "time")
            || crate::zero_dates::target_type(b) == Some(spg_storage::DataType::Timestamp)
    };
    let Some((base, rest)) = name.split_once('(') else {
        return if temporal(&name) {
            CastFsp::Bare
        } else {
            CastFsp::Operand
        };
    };
    match rest.trim_end_matches(')').parse::<u8>() {
        Ok(d) if temporal(base) && d <= 6 => CastFsp::Declared(d),
        _ => CastFsp::Operand,
    }
}
