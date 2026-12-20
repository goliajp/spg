//! MySQL's all-zero DATE and DATETIME, `0000-00-00` and `0000-00-00
//! 00:00:00`: stored values that are no day, so no calendar arithmetic,
//! time zone or rounding applies to them. They sort before every finite
//! date and equal each other whichever type holds them.

#[cfg(feature = "std")]
extern crate std;

use core::cmp::Ordering;

use alloc::string::String;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal};
use spg_storage::{DataType, Value};

use crate::eval::EvalError;

const DATE_TEXT: &str = "0000-00-00";
const DATETIME_TEXT: &str = "0000-00-00 00:00:00";

/// The cast targets a zero value is written back through. No session can
/// read the text alone in every `sql_mode`.
const DATE_TARGET: &str = "__spg_mysql_zero_date";
const DATETIME_TARGET: &str = "__spg_mysql_zero_datetime";

/// The error of a PostgreSQL client that reads the zero value `v`, as a
/// column of type `ty` (else the value's own) and of name `column`;
/// `None` for any other value.
#[must_use]
pub fn unrepresentable(
    v: &Value<'_>,
    ty: Option<DataType>,
    column: Option<&str>,
) -> Option<EvalError> {
    let (kind, own) = match v {
        Value::ZeroDate => ("date", DataType::Date),
        Value::ZeroTimestamp => ("datetime", DataType::Timestamp),
        _ => return None,
    };
    let ty = ty.filter(|t| {
        matches!(
            t,
            DataType::Date | DataType::Timestamp | DataType::Timestamptz
        )
    });
    let ty = crate::conversions::pg_type_name_for_error(ty.unwrap_or(own));
    let of = column.map_or_else(String::new, |c| alloc::format!(" in column \"{c}\""));
    let shown = text(v)?;
    Some(EvalError::Raised {
        sqlstate: "22008".into(),
        message: alloc::format!("MySQL zero {kind} '{shown}'{of} cannot be represented as {ty}"),
    })
}

/// Refuse the first zero value among `values` or in a record of them, which
/// no PostgreSQL array, function, text or JSON takes.
pub(crate) fn refuse(values: &[Value<'_>]) -> Result<(), EvalError> {
    values
        .iter()
        .find_map(zero_in)
        .and_then(|v| unrepresentable(v, None, None))
        .map_or(Ok(()), Err)
}

/// [`refuse`] for an expression that a MySQL client may read, when `mysql`.
pub(crate) fn refuse_unless(mysql: bool, values: &[Value<'_>]) -> Result<(), EvalError> {
    if mysql && !refuses() {
        return Ok(());
    }
    refuse(values)
}

/// The zero value `v` is or holds in a record.
pub(crate) fn zero_in<'v, 'a>(v: &'v Value<'a>) -> Option<&'v Value<'a>> {
    match v {
        Value::ZeroDate | Value::ZeroTimestamp => Some(v),
        Value::Composite(fields) => fields.iter().find_map(|(_, f)| zero_in(f)),
        Value::RecordArray(items) => items.iter().find_map(zero_in),
        _ => None,
    }
}

/// The text of a zero value, without a fraction; `None` for any other.
#[must_use]
pub fn text(v: &Value<'_>) -> Option<&'static str> {
    match v {
        Value::ZeroDate => Some(DATE_TEXT),
        Value::ZeroTimestamp => Some(DATETIME_TEXT),
        _ => None,
    }
}

/// [`text`] with the fraction a column of `fsp` digits shows.
pub(crate) fn text_fsp(v: &Value<'_>, fsp: u8) -> String {
    let mut out = String::from(text(v).unwrap_or_default());
    if fsp > 0 && matches!(v, Value::ZeroTimestamp) {
        out.push('.');
        out.extend(core::iter::repeat_n('0', usize::from(fsp.min(6))));
    }
    out
}

#[must_use]
pub fn is_zero(v: &Value<'_>) -> bool {
    matches!(v, Value::ZeroDate | Value::ZeroTimestamp)
}

/// Where a zero value sorts among its type's integers: after -infinity,
/// before every finite date.
pub(crate) fn place(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::ZeroDate => Some(i64::from(i32::MIN) + 1),
        Value::ZeroTimestamp => Some(i64::MIN + 1),
        _ => None,
    }
}

/// How two dates or datetimes order when either is zero: before every
/// finite one, after -infinity, equal to the other zero.
#[must_use]
pub fn order(a: &Value<'_>, b: &Value<'_>) -> Option<Ordering> {
    let against = |v: &Value<'_>| match v {
        Value::ZeroDate | Value::ZeroTimestamp => Some(Ordering::Equal),
        Value::Date(i32::MIN) | Value::Timestamp(i64::MIN) | Value::Timestamptz(i64::MIN) => {
            Some(Ordering::Greater)
        }
        Value::Date(_) | Value::Timestamp(_) | Value::Timestamptz(_) => Some(Ordering::Less),
        _ => None,
    };
    match (is_zero(a), is_zero(b)) {
        (true, _) => against(b),
        (false, true) => against(a).map(Ordering::reverse),
        _ => None,
    }
}

/// [`order`] of two values a MySQL statement compares, either of them a
/// string: `0000-00-00` beside a date, or any date beside a zero one.
pub(crate) fn text_order(a: &Value<'_>, b: &Value<'_>) -> Option<Ordering> {
    use crate::eval::mysql_dates;
    let read = |v: &Value<'_>| match v {
        Value::Text(s) => Some(mysql_dates::zero(s).or_else(|| mysql_dates::whole(s))?.0),
        v => Some(v.clone().into_owned()),
    };
    let one_text = matches!(a, Value::Text(_)) != matches!(b, Value::Text(_));
    if !one_text || !crate::mysql_div_zero::active() {
        return None;
    }
    order(&read(a)?, &read(b)?)
}

/// How the running MySQL statement takes a zero date.
#[derive(Clone, Copy, Default)]
pub(crate) struct Taken {
    /// Its `sql_mode` has no `NO_ZERO_DATE`.
    reads: bool,
    /// Its client is PostgreSQL's, whose types hold none.
    refuses: bool,
}

#[cfg(feature = "std")]
std::thread_local! {
    static TAKEN: core::cell::Cell<Taken> = const {
        core::cell::Cell::new(Taken { reads: false, refuses: false })
    };
}

/// Begin a statement of a MySQL session whose `sql_mode` is `mode` (`None`
/// for MySQL's default) and whose client `refuses` a zero date; what held
/// before, for [`leave`]. A release before 9.2.0 read none, so the
/// statements it logged do not.
pub(crate) fn enter(mode: Option<&str>, refuses: bool) -> Taken {
    let reads = mode.is_some_and(|m| !m.to_ascii_uppercase().contains("NO_ZERO_DATE"))
        && !crate::replay_mode::older_release();
    let now = Taken { reads, refuses };
    #[cfg(feature = "std")]
    return TAKEN.with(|t| t.replace(now));
    #[cfg(not(feature = "std"))]
    now
}

pub(crate) fn leave(was: Taken) {
    #[cfg(feature = "std")]
    TAKEN.with(|t| t.set(was));
    #[cfg(not(feature = "std"))]
    let _ = was;
}

fn taken() -> Taken {
    #[cfg(feature = "std")]
    return TAKEN.with(core::cell::Cell::get);
    #[cfg(not(feature = "std"))]
    Taken::default()
}

/// Whether the running statement reads `0000-00-00` as a date.
pub(crate) fn readable() -> bool {
    taken().reads
}

/// Whether the running MySQL statement answers a PostgreSQL client, to
/// which every reading of a zero date is an error.
pub(crate) fn refuses() -> bool {
    taken().refuses
}

/// Whether a zero value the running MySQL statement writes to a date column
/// is refused, or warned of, as a written `0000-00-00` is. A statement a
/// release before 9.2.0 logged stored it.
pub(crate) fn unwelcome(v: &Value<'_>) -> bool {
    is_zero(v) && !readable() && !crate::replay_mode::older_release()
}

/// What a cast of the zero value `v` gives; `None` when the cast's own rules
/// answer. MySQL's DATE and DATETIME casts make it NULL under
/// `NO_ZERO_DATE`.
pub(crate) fn cast(
    v: &Value<'_>,
    target: &CastTarget,
    mysql: bool,
) -> Option<Result<Value<'static>, EvalError>> {
    if let Some(v) = of_target(v, target) {
        return Some(Ok(v));
    }
    let zero = zero_in(v)?;
    if !mysql || refuses() {
        return unrepresentable(zero, None, None).map(Err);
    }
    if !is_zero(v) {
        return None;
    }
    let ty = match target {
        CastTarget::Date => DataType::Date,
        CastTarget::Timestamp | CastTarget::Timestamptz => DataType::Timestamp,
        CastTarget::Int | CastTarget::BigInt | CastTarget::Float => DataType::BigInt,
        CastTarget::Named(n) => crate::conversions::type_name_to_data_type(n)?,
        _ => return None,
    };
    Some(match ty {
        DataType::Date | DataType::Timestamp | DataType::Timestamptz if !readable() => {
            Ok(Value::Null)
        }
        DataType::Date => Ok(Value::ZeroDate),
        DataType::Timestamp | DataType::Timestamptz => Ok(Value::ZeroTimestamp),
        DataType::Time => Ok(Value::Time(0)),
        t if crate::eval::is_numeric_type(t) => {
            crate::eval::cast::cast_value_ref_in(Value::BigInt(0), target, mysql)
        }
        _ => return None,
    })
}

/// `v` as an expression that reads back as it under any `sql_mode`;
/// `None` for any other value.
pub(crate) fn literal(v: &Value<'_>) -> Option<Expr> {
    literal_fsp(v, None)
}

/// [`literal`] of a column that shows `fsp` digits of a second.
pub(crate) fn literal_fsp(v: &Value<'_>, fsp: Option<u8>) -> Option<Expr> {
    let target = match (v, fsp) {
        (Value::ZeroDate, _) => DATE_TARGET.into(),
        (Value::ZeroTimestamp, None) => DATETIME_TARGET.into(),
        (Value::ZeroTimestamp, Some(n)) => alloc::format!("{DATETIME_TARGET}({n})"),
        _ => return None,
    };
    Some(Expr::Cast {
        expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text(v)?.into()))),
        target: CastTarget::Named(target),
    })
}

/// What an operator other than a comparison makes of a zero value, which
/// is no day to count from: NULL in MySQL, but 0 to a bit operator; an error
/// in PostgreSQL.
pub(crate) fn operator(
    op: BinOp,
    l: &Value<'_>,
    r: &Value<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let compares = matches!(
        op,
        BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
    );
    if compares {
        return None;
    }
    let zero = zero_in(l).or_else(|| zero_in(r))?;
    if crate::mysql_div_zero::active() && !refuses() {
        if !(is_zero(l) || is_zero(r)) {
            return None;
        }
        let digits = |v: &Value<'_>| {
            let v = v.clone().into_owned();
            crate::eval::mysql_operands::temporal_number(v)
        };
        return Some(match op {
            BinOp::BitOr | BinOp::BitAnd | BinOp::BitXor => {
                crate::eval::binop::apply_binary(op, digits(l), digits(r))
            }
            _ => Ok(Value::Null),
        });
    }
    unrepresentable(zero, None, None).map(Err)
}

/// `v` as the constant a statement's text holds.
pub(crate) fn written(v: Value<'_>) -> Expr {
    literal(&v).unwrap_or_else(|| Expr::Literal(crate::clock::value_to_literal(v)))
}

/// The type of the cast target `name` that [`literal`] writes.
pub(crate) fn target_type(name: &str) -> Option<DataType> {
    match name.split('(').next()? {
        DATE_TARGET => Some(DataType::Date),
        DATETIME_TARGET => Some(DataType::Timestamp),
        _ => None,
    }
}

/// What a cast to `target` that [`literal`] wrote reads as.
pub(crate) fn of_target(v: &Value<'_>, target: &CastTarget) -> Option<Value<'static>> {
    let CastTarget::Named(name) = target else {
        return None;
    };
    match (target_type(name)?, v) {
        (DataType::Date, Value::Text(s)) if s == DATE_TEXT => Some(Value::ZeroDate),
        (DataType::Timestamp, Value::Text(s)) if s == DATETIME_TEXT => Some(Value::ZeroTimestamp),
        _ => None,
    }
}
