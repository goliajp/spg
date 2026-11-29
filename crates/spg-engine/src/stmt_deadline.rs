//! The running statement's `statement_timeout`, for what runs inside it
//! without its cancel token in hand: a PL/pgSQL body's loops and the SQL
//! it runs, and the `pg_sleep` it books for the host to serve. PostgreSQL
//! cancels all of these when the time is up, and the statement is undone.
//! The timeout fires once: a statement that catches it runs on without one.

#[cfg(feature = "std")]
extern crate std;

use crate::cancel::{CancelToken, MonotonicNowFn};

type Deadline = (MonotonicNowFn, u64);

#[cfg(feature = "std")]
std::thread_local! {
    static DEADLINE: core::cell::Cell<Option<Deadline>> = const { core::cell::Cell::new(None) };
    /// A body's loop asks the host about a cancel once in this many checks.
    static TICK: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// The instants of the timeouts that fired last, shared by every thread a
/// statement runs on; a statement's instant is never another's. Read only
/// once an instant has passed.
static FIRED: spin::Mutex<([u64; 64], usize)> = spin::Mutex::new(([0; 64], 0));

/// Whether the timeout ending at `at` has fired.
pub(crate) fn fired(at: u64) -> bool {
    FIRED.lock().0.contains(&at)
}

/// The timeout ending at `at` has fired, and is no longer the statement's.
pub(crate) fn fire(at: u64) {
    let mut f = FIRED.lock();
    let (ring, next) = &mut *f;
    if !ring.contains(&at) {
        ring[*next] = at;
        *next = (*next + 1) % ring.len();
    }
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
    return DEADLINE.get().filter(|(_, at)| !fired(*at));
    #[cfg(not(feature = "std"))]
    None
}

/// Whether the running statement's timeout is what has fired.
pub(crate) fn timed_out() -> bool {
    #[cfg(feature = "std")]
    return DEADLINE.get().is_some_and(|(_, at)| fired(at));
    #[cfg(not(feature = "std"))]
    false
}

/// The timeout as a body's handler sees it, which `WHEN query_canceled` catches.
pub(crate) fn caught() -> (alloc::borrow::Cow<'static, str>, alloc::string::String) {
    (SQLSTATE.into(), MESSAGE.into())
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

/// `Err` once the statement's time is up or its client asked to cancel
/// it, as a body's loop asks it.
pub(crate) fn check(function: &str) -> Result<(), crate::triggers::TriggerError> {
    #[cfg(feature = "std")]
    if TICK.replace(TICK.get().wrapping_add(1)) % 256 == 0 && crate::host::cancel_requested() {
        return Err(crate::triggers::TriggerError::Sql {
            function: function.into(),
            sqlstate: SQLSTATE.into(),
            message: "canceling statement due to user request".into(),
        });
    }
    match current() {
        Some((now, at)) if now() >= at => fire(at),
        _ => return Ok(()),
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
    match current().map(|(now, at)| (at.saturating_sub(now()), at)) {
        Some((left, at)) if before.saturating_add(micros) > left => {
            fire(at);
            booked.store(left, Relaxed);
            Err(crate::eval::EvalError::Raised {
                sqlstate: SQLSTATE.into(),
                message: MESSAGE.into(),
            })
        }
        _ => Ok(()),
    }
}
