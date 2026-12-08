//! The timestamp series, stepped on the session's clock or, with a fourth
//! argument, on the clock of the zone it names (`generate_series(a, b,
//! '1 day', 'Europe/Paris')` keeps local midnight across a DST change).

use super::*;

/// The error PostgreSQL gives a zone it does not know.
pub(super) fn check_zone(zone: &str, ctx: &EvalContext<'_>) -> Result<(), EngineError> {
    match ctx.zone_offset_at(zone, 0) {
        Some(_) => Ok(()),
        None => Err(EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("22023"),
            message: alloc::format!("time zone \"{zone}\" not recognized"),
        }),
    }
}

/// The error for a fourth argument that is not text.
pub(super) fn zone_not_text(v: Option<Value<'static>>) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "generate_series(): the zone must be text, got {}",
        crate::conversions::pg_type_name_for_error_opt(v.and_then(|v| v.data_type()))
    ))
}

/// `ts` plus `months` and `days` on `zone`'s wall clock, then `micros`.
fn step_in_zone(
    ts: i64,
    (months, days, micros): (i64, i64, i64),
    ctx: &EvalContext<'_>,
    zone: &str,
) -> Result<i64, EngineError> {
    let off = ctx.zone_offset_at(zone, ts).unwrap_or(0);
    let local = eval::zone_wall::wall_in_zone(ctx, None, i128::from(ts) + i128::from(off), 0)?;
    let stepped = eval::add_interval_to_micros(local, months, days, 0)?;
    let back = eval::zone_wall::wall_in_zone(ctx, Some(zone), i128::from(stepped), off)?;
    eval::add_interval_to_micros(back, 0, 0, micros).map_err(EngineError::Eval)
}

/// v7.17.0 Phase 3.10 — timestamp-mode generate_series. step is a
/// `Value::Interval { months, micros }` per the caller's guard;
/// each iteration adds the interval via `apply_binary_interval`
/// so month-shifting handles short-month rollover (PG semantics).
pub(super) fn timestamps(
    start: i64,
    stop: i64,
    step: Value,
    zone: Option<(&EvalContext<'_>, Option<&str>)>,
    cancel: &CancelToken<'_>,
) -> Result<alloc::vec::Vec<Row<'static>>, EngineError> {
    let (months, days, micros) = match &step {
        Value::Interval {
            months,
            days,
            micros,
            kind,
        } => (*months, *days, *micros),
        _ => unreachable!("caller guards step.is_interval"),
    };
    if months == 0 && days == 0 && micros == 0 {
        return Err(EngineError::Unsupported(
            "generate_series(): INTERVAL step cannot be zero".into(),
        ));
    }
    let ascending = months > 0 || days > 0 || micros > 0;
    let mut out = alloc::vec::Vec::new();
    let mut cur = Value::Timestamp(start);
    const MAX_ROWS: usize = 10_000_000;
    loop {
        cancel.check()?;
        let cur_t = match cur {
            Value::Timestamp(t) => t,
            _ => unreachable!("loop invariant: cur is Timestamp"),
        };
        if (ascending && cur_t > stop) || (!ascending && cur_t < stop) {
            break;
        }
        out.push(Row::new(alloc::vec![Value::Timestamp(cur_t)]));
        if out.len() > MAX_ROWS {
            return Err(EngineError::Unsupported(alloc::format!(
                "generate_series(): exceeded {MAX_ROWS} rows; \
                 narrow start/stop or use a larger step"
            )));
        }
        // a timestamptz series steps its calendar part on the session's
        // clock, or on the clock of the zone it names
        if let Some((ctx, named)) = zone.filter(|_| months != 0 || days != 0) {
            let step = (i64::from(months), i64::from(days), micros);
            cur = Value::Timestamp(match named {
                Some(z) => step_in_zone(cur_t, step, ctx, z)?,
                None => eval::step_in_session_zone(cur_t, step, ctx)?,
            });
            continue;
        }
        let next = eval::apply_binary_interval(
            spg_sql::ast::BinOp::Add,
            &cur,
            &Value::Interval {
                months,
                days,
                micros,
                kind: spg_storage::IntervalKind::Finite,
            },
        );
        cur = match next {
            Ok(Some(v)) => v,
            Ok(None) => break,
            // a step past the end of the range has passed a finite stop as well
            Err(_) if stop != i64::MAX && stop != i64::MIN => break,
            Err(e) => return Err(EngineError::Eval(e)),
        };
    }
    Ok(out)
}
