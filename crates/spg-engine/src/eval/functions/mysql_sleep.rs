//! MySQL's `SLEEP(n)`, as MySQL 9.7 answers it: `n` seconds on each row
//! it is evaluated for, booked for the host to serve as `pg_sleep` is; 0
//! as the answer; a string read by its leading number (`'abc'` warns and
//! sleeps for none); NULL or a negative number is error 1210
//! `Incorrect arguments to sleep.`. SPG answered 0 at once.

use spg_storage::Value;

use crate::eval::{EvalContext, EvalError, mysql_number_of, value_to_f64};

pub(super) fn sleep(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let refused = || EvalError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("HY000"),
        message: alloc::string::String::from("Incorrect arguments to sleep."),
    };
    let secs = match args.first() {
        None | Some(Value::Null) => return Err(refused()),
        Some(Value::Text(t) | Value::BpChar(t)) => value_to_f64(&mysql_number_of(t)),
        Some(v) => value_to_f64(v),
    }
    .unwrap_or(0.0);
    if secs < 0.0 {
        return Err(refused());
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let micros = (secs * 1_000_000.0) as u64;
    if let Some(e) = ctx.engine
        && micros > 0
    {
        e.book_sleep_us(micros)?;
    }
    Ok(Value::Int(0))
}
