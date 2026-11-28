//! The running statement's `statement_timeout`, for what runs inside it
//! without its cancel token in hand: a PL/pgSQL body's loops and the SQL
//! it runs, and the `pg_sleep` it books for the host to serve. PostgreSQL
//! cancels all of these when the time is up, and the statement is undone.

#[cfg(feature = "std")]
extern crate std;

use crate::cancel::{CancelToken, MonotonicNowFn};

type Deadline = (MonotonicNowFn, u64);

#[cfg(feature = "std")]
std::thread_local! {
    static DEADLINE: core::cell::Cell<Option<Deadline>> = const { core::cell::Cell::new(None) };
}

pub(crate) const SQLSTATE: &str = "57014";
pub(crate) const MESSAGE: &str = "canceling statement due to statement timeout";

/// While it lives, the statement `cancel` belongs to is the one running.
pub(crate) struct Scope(Option<Deadline>);

pub(crate) fn enter(cancel: CancelToken<'_>) -> Scope {
    #[cfg(feature = "std")]
    return Scope(DEADLINE.replace(cancel.deadline_parts()));
    #[cfg(not(feature = "std"))]
    Scope(cancel.deadline_parts())
}

impl Drop for Scope {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        DEADLINE.set(self.0);
    }
}

fn current() -> Option<Deadline> {
    #[cfg(feature = "std")]
    return DEADLINE.get();
    #[cfg(not(feature = "std"))]
    None
}

/// How long the statement has left; `None` when it has no timeout.
pub(crate) fn remaining_us() -> Option<u64> {
    current().map(|(now, at)| at.saturating_sub(now()))
}

/// A token for the SQL a body runs, which times out with its statement.
pub(crate) fn token() -> CancelToken<'static> {
    match current() {
        Some((now, at)) => CancelToken::none().with_deadline(now, at),
        None => CancelToken::none(),
    }
}

/// `Err` once the statement's time is up, as a body's loop asks it.
pub(crate) fn check(function: &str) -> Result<(), crate::triggers::TriggerError> {
    if remaining_us() != Some(0) {
        return Ok(());
    }
    Err(crate::triggers::TriggerError::Sql {
        function: function.into(),
        sqlstate: SQLSTATE.into(),
        message: MESSAGE.into(),
    })
}

/// Book `micros` more of `pg_sleep` on `booked`. One the statement has no
/// time left for books what is left and cancels the statement.
pub(crate) fn book(
    booked: &core::sync::atomic::AtomicU64,
    micros: u64,
) -> Result<(), crate::eval::EvalError> {
    use core::sync::atomic::Ordering::Relaxed;
    let before = booked.fetch_add(micros, Relaxed);
    match remaining_us() {
        Some(left) if before.saturating_add(micros) > left => {
            booked.store(left, Relaxed);
            Err(crate::eval::EvalError::Raised {
                sqlstate: SQLSTATE.into(),
                message: MESSAGE.into(),
            })
        }
        _ => Ok(()),
    }
}
