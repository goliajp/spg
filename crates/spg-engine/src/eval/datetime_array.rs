//! Dates, timestamps and timestamps with time zone in arrays meet as they
//! do in PostgreSQL: in an `ARRAY[…]` constructor or beside each other
//! under `||` the elements are brought to the widest of the three (date,
//! then timestamp, then timestamptz), and a cast between their arrays
//! converts element by element. Crossing to or from timestamptz reads the
//! wall clock in the session zone, and a timestamptz value alone cannot be
//! told from a timestamp, so this works from the expressions and the
//! context rather than from the values.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError, SessionCoercion};

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Kind {
    Date,
    Timestamp,
    Timestamptz,
}

const DAY: i64 = 86_400_000_000;

impl Kind {
    fn of_type(t: DataType) -> Option<Self> {
        Some(match t {
            DataType::Date => Self::Date,
            DataType::Timestamp => Self::Timestamp,
            DataType::Timestamptz => Self::Timestamptz,
            _ => return None,
        })
    }

    fn target(self) -> CastTarget {
        match self {
            Self::Date => CastTarget::Date,
            Self::Timestamp => CastTarget::Timestamp,
            Self::Timestamptz => CastTarget::Timestamptz,
        }
    }

    fn array(self, xs: Vec<Option<i64>>) -> Value<'static> {
        match self {
            // a date read from a date or narrowed to one fits in i32
            Self::Date => Value::DateArray(xs.into_iter().map(|x| x.map(|d| d as i32)).collect()),
            Self::Timestamp => Value::TimestampArray(xs),
            Self::Timestamptz => Value::TimestamptzArray(xs),
        }
    }
}

/// Where a wall clock reading and an instant meet: the session zone of an
/// evaluation, or of an assignment (UTC when it has none).
#[derive(Clone, Copy)]
enum Zone<'a> {
    Eval(&'a EvalContext<'a>),
    Assign(Option<&'a SessionCoercion>),
}

impl Zone<'_> {
    fn wall(self, utc: i64) -> i64 {
        match self {
            Self::Eval(ctx) => utc + ctx.session_tz_offset_at(utc),
            Self::Assign(c) => c.and_then(|c| c.utc_to_wall(utc)).unwrap_or(utc),
        }
    }

    fn utc(self, wall: i64) -> i64 {
        match self {
            Self::Eval(ctx) => ctx.session_localize(wall),
            Self::Assign(c) => c.and_then(|c| c.wall_to_utc(wall)?.ok()),
        }
        .unwrap_or(wall)
    }
}

/// `x`, a day number for a date and microseconds otherwise, as `to`.
fn convert(x: i64, from: Kind, to: Kind, zone: Zone<'_>) -> i64 {
    if from == to {
        return x;
    }
    let infinite = match (from, x) {
        (Kind::Date, x) if x == i64::from(i32::MAX) => Some(true),
        (Kind::Date, x) if x == i64::from(i32::MIN) => Some(false),
        (Kind::Date, _) => None,
        (_, i64::MAX) => Some(true),
        (_, i64::MIN) => Some(false),
        _ => None,
    };
    if let Some(positive) = infinite {
        return match (to, positive) {
            (Kind::Date, true) => i64::from(i32::MAX),
            (Kind::Date, false) => i64::from(i32::MIN),
            (_, true) => i64::MAX,
            (_, false) => i64::MIN,
        };
    }
    let wall = match from {
        Kind::Date => x * DAY,
        Kind::Timestamp => x,
        Kind::Timestamptz => zone.wall(x),
    };
    match to {
        Kind::Date => wall.div_euclid(DAY),
        Kind::Timestamp => wall,
        Kind::Timestamptz => zone.utc(wall),
    }
}

fn convert_all(xs: Vec<Option<i64>>, from: Kind, to: Kind, zone: Zone<'_>) -> Vec<Option<i64>> {
    xs.into_iter()
        .map(|x| x.map(|x| convert(x, from, to, zone)))
        .collect()
}

/// A scalar's kind and value; a timestamp is a timestamptz when its
/// expression is one.
fn scalar(e: &Expr, v: &Value<'_>, ctx: &EvalContext<'_>) -> Option<(Kind, i64)> {
    match v {
        Value::Date(d) => Some((Kind::Date, i64::from(*d))),
        Value::Timestamp(t) => {
            let tz = ctx.is_timestamptz(e);
            Some((
                if tz {
                    Kind::Timestamptz
                } else {
                    Kind::Timestamp
                },
                *t,
            ))
        }
        _ => None,
    }
}

fn array(v: &Value<'_>) -> Option<(Kind, Vec<Option<i64>>)> {
    Some(match v {
        Value::DateArray(xs) => (Kind::Date, xs.iter().map(|x| x.map(i64::from)).collect()),
        Value::TimestampArray(xs) => (Kind::Timestamp, xs.clone()),
        Value::TimestamptzArray(xs) => (Kind::Timestamptz, xs.clone()),
        _ => return None,
    })
}

/// `ARRAY[…]` over evaluated `values` when one of them is a date or a
/// timestamp and every other is one too, a null or an untyped literal; an
/// untyped literal is read as the array's element type.
pub(super) fn constructor(
    items: &[Expr],
    values: &[Value<'static>],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    crate::zero_dates::refuse(values)?;
    if !values
        .iter()
        .any(|v| matches!(v, Value::Date(_) | Value::Timestamp(_)))
    {
        return Ok(None);
    }
    let mut known = Vec::with_capacity(values.len());
    for (e, v) in items.iter().zip(values) {
        known.push(match (e, v) {
            (_, Value::Null) => None,
            (Expr::Literal(Literal::String(_)), _) => None,
            _ => match scalar(e, v, ctx) {
                Some(kv) => Some(kv),
                None => return Ok(None),
            },
        });
    }
    let Some(to) = known
        .iter()
        .flatten()
        .map(|(k, _)| *k)
        .reduce(|a, b| if b > a { b } else { a })
    else {
        return Ok(None);
    };
    let mut xs = Vec::with_capacity(values.len());
    for ((e, v), k) in items.iter().zip(values).zip(known) {
        xs.push(match (k, v) {
            (Some((from, x)), _) => Some(convert(x, from, to, Zone::Eval(ctx))),
            (None, Value::Null) => None,
            (None, _) => {
                let cast = Expr::Cast {
                    expr: Box::new(e.clone()),
                    target: to.target(),
                };
                match super::eval_expr(&cast, row, ctx)? {
                    Value::Date(d) => Some(i64::from(d)),
                    Value::Timestamp(t) => Some(t),
                    _ => None,
                }
            }
        });
    }
    Ok(Some(to.array(xs)))
}

/// `||`, `array_append` or `array_prepend` with an array of dates or
/// timestamps on one side and an array or value of them on the other.
pub(super) fn concat(
    (le, l): (&Expr, &Value<'static>),
    (re, r): (&Expr, &Value<'static>),
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    if ctx.mysql_dialect || (l.is_null() && r.is_null()) {
        return None;
    }
    // a NULL array is an empty one of its declared type
    let array_side = |e: &Expr, v: &Value<'static>| {
        array(v).or_else(|| {
            let t = crate::describe::describe_expr_type(e, ctx.columns).filter(|_| v.is_null())?;
            Some((
                Kind::of_type(crate::conversions::array_element_type(t)?)?,
                Vec::new(),
            ))
        })
    };
    let side =
        |e: &Expr, v: &Value<'static>| scalar(e, v, ctx).map(|(k, x)| (k, alloc::vec![Some(x)]));
    let (la, ra) = (array_side(le, l), array_side(re, r));
    if la.is_none() && ra.is_none() {
        return None;
    }
    let ((lk, lx), (rk, rx)) = (la.or_else(|| side(le, l))?, ra.or_else(|| side(re, r))?);
    let to = if rk > lk { rk } else { lk };
    let mut xs = convert_all(lx, lk, to, Zone::Eval(ctx));
    xs.extend(convert_all(rx, rk, to, Zone::Eval(ctx)));
    Some(to.array(xs))
}

/// A cast from an array of dates or timestamps to an array of another of
/// them.
pub(super) fn cast(
    v: &Value<'static>,
    target: &CastTarget,
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    let CastTarget::Named(n) = target else {
        return None;
    };
    let base = n.trim().strip_suffix("_array")?.to_ascii_lowercase();
    let to = Kind::of_type(crate::conversions::type_name_to_data_type(&base)?)?;
    let (from, xs) = array(v)?;
    (from != to).then(|| to.array(convert_all(xs, from, to, Zone::Eval(ctx))))
}

/// An array of dates or timestamps assigned to a column of an array of
/// another of them, read in the assignment's session zone `c`.
pub(crate) fn assign(
    v: Value<'static>,
    column: DataType,
    c: Option<&SessionCoercion>,
) -> Value<'static> {
    let Some(to) = crate::conversions::array_element_type(column).and_then(Kind::of_type) else {
        return v;
    };
    match array(&v) {
        Some((from, xs)) if from != to => to.array(convert_all(xs, from, to, Zone::Assign(c))),
        _ => v,
    }
}

/// Apply a temporal type modifier to an array's elements without moving its bounds.
pub(super) fn round_elements(
    v: Value<'static>,
    instant: impl Fn(i64) -> Result<i64, EvalError> + Copy,
    clock: impl Fn(i64) -> Result<i64, EvalError> + Copy,
) -> Result<Value<'static>, EvalError> {
    let each = |xs: Vec<Option<i64>>, f: &dyn Fn(i64) -> Result<i64, EvalError>| {
        xs.into_iter()
            .map(|x| x.map(f).transpose())
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(match v {
        Value::Shaped(mut a) => {
            a.items = round_elements(a.items, instant, clock)?;
            Value::Shaped(a)
        }
        Value::TimestampArray(xs) => Value::TimestampArray(each(xs, &instant)?),
        Value::TimestamptzArray(xs) => Value::TimestamptzArray(each(xs, &instant)?),
        Value::TimeArray(xs) => Value::TimeArray(each(xs, &clock)?),
        Value::TimeTzArray(xs) => Value::TimeTzArray(
            xs.into_iter()
                .map(|x| x.map(|(us, offset)| Ok((clock(us)?, offset))).transpose())
                .collect::<Result<Vec<_>, EvalError>>()?,
        ),
        other => other,
    })
}
