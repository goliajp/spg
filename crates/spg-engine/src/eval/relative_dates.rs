//! The relative date words `today`, `tomorrow`, `yesterday` and `now`,
//! read against the transaction clock in the session's time zone: a date
//! is the session's calendar day, `now` its current instant, and a time of
//! day may follow a day word (`'today 10:00'`).

use spg_sql::ast::{BinOp, CastTarget, Expr};
use spg_storage::{DataType, Value};

use super::{EvalContext, EvalError};

const DAY: i64 = 86_400_000_000;

/// The kind of value a cast target asks for, by its base name.
enum Kind {
    Date,
    Timestamp,
    Timestamptz,
    Time,
    TimeTz,
}

fn kind(target: &CastTarget) -> Option<Kind> {
    Some(match target {
        CastTarget::Date => Kind::Date,
        CastTarget::Timestamp => Kind::Timestamp,
        CastTarget::Timestamptz => Kind::Timestamptz,
        CastTarget::Named(name) => {
            let base = name.split('(').next()?.trim().to_ascii_lowercase();
            match base.as_str() {
                "timestamp" => Kind::Timestamp,
                "timestamptz" => Kind::Timestamptz,
                "time" => Kind::Time,
                "timetz" => Kind::TimeTz,
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// The value `text` names when it is a relative date word, of the kind
/// `target` asks for; none for any other text or without a clock. A cast
/// with a precision rounds the value this gives.
pub(super) fn relative_date(
    text: &str,
    target: &CastTarget,
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    let kind = kind(target)?;
    let lower = text.trim().to_ascii_lowercase();
    let (word, rest) = lower
        .split_once(char::is_whitespace)
        .unwrap_or((lower.as_str(), ""));
    let shift = match word {
        "today" => 0,
        "tomorrow" => 1,
        "yesterday" => -1,
        "now" if rest.trim().is_empty() => 0,
        _ => return None,
    };
    // the statement's instant, which a replay reads again
    let now = crate::clock::stmt_start_micros().or_else(|| ctx.clock.map(|c| c()))?;
    let offset = ctx.session_tz_offset_at(now);
    let local_now = now + offset;
    let wall = if word == "now" {
        local_now
    } else {
        let at = if rest.trim().is_empty() {
            0
        } else {
            crate::conversions::parse_time_str(rest)?
        };
        (local_now.div_euclid(DAY) + shift) * DAY + at
    };
    let to_utc = |wall: i64| {
        ctx.session_gucs
            .and_then(|g| g.get("timezone"))
            .and_then(|zone| ctx.zone_local_to_utc(zone, wall))
            .unwrap_or(wall - offset)
    };
    Some(match kind {
        Kind::Date => Value::Date(i32::try_from(wall.div_euclid(DAY)).ok()?),
        Kind::Timestamp => Value::Timestamp(wall),
        Kind::Timestamptz => Value::Timestamp(to_utc(wall)),
        Kind::Time => Value::Time(wall.rem_euclid(DAY)),
        Kind::TimeTz => Value::TimeTz {
            us: wall.rem_euclid(DAY),
            offset_secs: i32::try_from(offset / 1_000_000).ok()?,
        },
    })
}

/// The cast that reads `text`, a relative date word, as a value of `ty`;
/// none for other text or a type that is not a date or a time.
/// Whether `text` starts with one of the relative words.
pub(crate) fn is_relative_word(text: &str) -> bool {
    crate::bump_counter!(crate::cost_counters::RELATIVE_WORD_SCANS);
    text.split_whitespace().next().is_some_and(|word| {
        ["now", "today", "tomorrow", "yesterday"]
            .iter()
            .any(|w| word.eq_ignore_ascii_case(w))
    })
}

pub(crate) fn relative_word_target(text: &str, ty: DataType) -> Option<CastTarget> {
    // only these types read the word, and the word test scans the text
    let temporal = matches!(
        ty,
        DataType::Date
            | DataType::Timestamp
            | DataType::Timestamptz
            | DataType::Time
            | DataType::TimeTz
    );
    if !temporal || !is_relative_word(text) {
        return None;
    }
    Some(match ty {
        DataType::Date => CastTarget::Date,
        DataType::Timestamp => CastTarget::Timestamp,
        DataType::Timestamptz => CastTarget::Timestamptz,
        DataType::Time => CastTarget::Named(alloc::string::String::from("time")),
        DataType::TimeTz => CastTarget::Named(alloc::string::String::from("timetz")),
        _ => return None,
    })
}

/// A date or timestamp compared with a string constant that is a relative
/// word (`d = 'today'`): the word read against the transaction clock, as
/// PostgreSQL reads the constant through the type's input. Off the hot
/// path: only a comparison that failed comes here.
#[cold]
pub(super) fn compare(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    l: &Value<'_>,
    r: &Value<'_>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let read = |e: &Expr, other: &Value<'_>| {
        let Expr::Literal(spg_sql::ast::Literal::String(word)) = e else {
            return None;
        };
        let target = match other {
            Value::Date(_) => CastTarget::Date,
            Value::Timestamp(_) => CastTarget::Timestamp,
            _ => return None,
        };
        relative_date(word, &target, ctx)
    };
    if let Some(v) = read(rhs, l) {
        return Some(super::compare(op, l, &v));
    }
    read(lhs, r).map(|v| super::compare(op, &v, r))
}
