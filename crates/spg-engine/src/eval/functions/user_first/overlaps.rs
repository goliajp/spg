//! `(start1, end1) OVERLAPS (start2, end2)`, as PostgreSQL 18.6 answers
//! it: an end may be an interval, read as the start plus it (in the
//! session's zone for a timestamptz); each period is half-open, either
//! endpoint may come first, and a NULL endpoint leaves the answer NULL only
//! where the other endpoints cannot decide it.

use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Row, Value};

use crate::eval::{EvalContext, EvalError};

/// The answer for an `overlaps` call of four arguments; `None` for another call.
pub(super) fn call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    if !name.eq_ignore_ascii_case("overlaps") || args.len() != 4 {
        return Ok(None);
    }
    let mut ends = [Value::Null, Value::Null, Value::Null, Value::Null];
    for pair in [0, 2] {
        ends[pair] = crate::eval::eval_expr(&args[pair], row, ctx)?;
        ends[pair + 1] = match crate::eval::eval_expr(&args[pair + 1], row, ctx)? {
            Value::Interval { .. } => {
                let end = Expr::Binary {
                    lhs: alloc::boxed::Box::new(args[pair].clone()),
                    op: BinOp::Add,
                    rhs: alloc::boxed::Box::new(args[pair + 1].clone()),
                };
                crate::eval::eval_expr(&end, row, ctx)?
            }
            v => v,
        };
    }
    // dates beside a timestamp (a date plus an interval is one) compare as their midnights
    if ends.iter().any(|v| matches!(v, Value::Timestamp(_))) {
        for v in &mut ends {
            if let Value::Date(d) = *v {
                *v = Value::Timestamp(crate::conversions::date_days_to_micros(d));
            }
        }
    }
    let [s1, e1, s2, e2] = ends;
    Ok(Some(answer(s1, e1, s2, e2)))
}

/// The answer for four endpoint values.
pub(crate) fn answer(
    s1: Value<'static>,
    e1: Value<'static>,
    s2: Value<'static>,
    e2: Value<'static>,
) -> Value<'static> {
    let cmp = |a: &Value<'_>, b: &Value<'_>| crate::orderby::value_cmp(a, b);
    // a period with one NULL endpoint is its other one, an end not known
    let period = |s: Value<'static>, e: Value<'static>| match (s.is_null(), e.is_null()) {
        (true, true) => None,
        (true, false) => Some((e, None)),
        (false, true) => Some((s, None)),
        (false, false) if cmp(&s, &e) == Ordering::Greater => Some((e, Some(s))),
        (false, false) => Some((s, Some(e))),
    };
    let (Some((s1, e1)), Some((s2, e2))) = (period(s1, e1), period(s2, e2)) else {
        return Value::Null;
    };
    // the later start falls inside the earlier period, or both start together with known ends
    let inside = |later: &Value<'_>, end: Option<&Value<'_>>| {
        end.map(|end| cmp(later, end) == Ordering::Less)
    };
    let decided = match cmp(&s1, &s2) {
        Ordering::Equal => (e1.is_some() && e2.is_some()).then_some(true),
        Ordering::Greater => match inside(&s1, e2.as_ref()) {
            Some(true) => Some(true),
            _ if e2.is_none() || e1.is_none() => None,
            other => other,
        },
        Ordering::Less => match inside(&s2, e1.as_ref()) {
            Some(true) => Some(true),
            _ if e1.is_none() || e2.is_none() => None,
            other => other,
        },
    };
    decided.map_or(Value::Null, Value::Bool)
}
