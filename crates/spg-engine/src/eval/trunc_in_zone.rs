//! `date_trunc(unit, timestamptz, zone)`: truncation on a zone's calendar.

use alloc::format;

use spg_storage::Value;

use super::{EvalContext, EvalError};

/// Truncate on `zone`'s local calendar and answer the UTC instant of that local boundary (a
/// boundary on the far side of a DST change is read back through the zone). An unknown zone is
/// refused first; an infinity stays itself, its unit checked as a finite instant's is (matches
/// PG18 behavior).
pub(super) fn date_trunc_in_zone(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    let Value::Text(zone) = &args[2] else {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "date_trunc() zone must be text, got {}",
                crate::conversions::pg_type_name_for_error_opt(args[2].data_type())
            ),
        });
    };
    let z = zone.trim();
    let ts = super::datetime::text_or_temporal_micros(&args[1], "date_trunc")?;
    let unknown = || EvalError::TypeMismatch {
        detail: format!("time zone \"{z}\" not recognized"),
    };
    let off = ctx.zone_offset_at(z, ts.clamp(super::zone_wall::TS_MIN, i64::MAX - 1));
    let off = off.ok_or_else(unknown)?;
    if ts == i64::MAX || ts == i64::MIN {
        super::datetime::date_trunc(&[args[0].clone(), Value::Timestamp(0)], ctx)?;
        return Ok(Value::Timestamp(ts));
    }
    // a clock past an i64 is truncated 2000 years earlier, then put back
    let (local, years) = match super::zone_wall::local_wall(ts, off) {
        (local, 0) => (
            super::zone_wall::wall_in_zone(ctx, None, i128::from(ts) + i128::from(off), 0)?,
            0,
        ),
        shifted => shifted,
    };
    let truncated = super::datetime::date_trunc(&[args[0].clone(), Value::Timestamp(local)], ctx)?;
    let Value::Timestamp(tl) = truncated else {
        return Ok(truncated);
    };
    let tl = super::zone_wall::restore_wall(tl, years);
    let utc = super::zone_wall::wall_in_zone(ctx, Some(z), tl, off)?;
    Ok(Value::Timestamp(utc))
}
