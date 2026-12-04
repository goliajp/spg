//! A statement that finds its lock taken sleeps here, outside every engine
//! section, until something it may be waiting for ends, and is then run
//! again.
//!
//! It used to retry on a timer (100 µs doubling to 5 ms), running the whole
//! statement each time: a connection waiting for a row held by an idle
//! transaction cost about a quarter of a core, and the retry loops did not
//! look at `pg_terminate_backend` or a shutdown. PostgreSQL's backend sleeps
//! on the lock and leaves the wait at once when cancelled or terminated.
//!
//! The engine moves an epoch on every release of a lock, a claim or an
//! advisory hold, and when a wait-for cycle names a victim
//! (`spg_engine::lock_waits::lock_release_epoch`). Each section notes the
//! epoch as it begins; a wait sleeps until the epoch differs from the one
//! its try began with, its connection is cancelled or terminated, or its
//! deadline comes. Whoever ends a section wakes the sleepers when the epoch
//! moved, and a cancel, a terminate or a shutdown wakes them all. The sleep
//! is also bounded, so a release the engine did not announce costs latency,
//! never a wait that does not end.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use spg_engine::lock_waits::lock_release_epoch;
use spg_engine::{CancelToken, EngineError};

/// Lock-wait counters, always on: `RETRIES` counts waits, `SLEEP_US` the
/// time spent in them.
pub(crate) static LOCK_WAIT_RETRIES: AtomicU64 = AtomicU64::new(0);
pub(crate) static LOCK_WAIT_SLEEP_US: AtomicU64 = AtomicU64::new(0);

static SLEEPERS: AtomicUsize = AtomicUsize::new(0);
static WOKEN_AT: AtomicU64 = AtomicU64::new(0);
static GATE: Mutex<()> = Mutex::new(());
static WAKE: Condvar = Condvar::new();

/// The longest one wait sleeps unwoken.
const UNANNOUNCED: Duration = Duration::from_millis(100);

thread_local! {
    static SEEN: Cell<u64> = const { Cell::new(0) };
}

/// A section begins on this thread: a wait after it sleeps until the
/// epoch moves past this.
pub(crate) fn section_begins() {
    SEEN.with(|c| c.set(lock_release_epoch()));
}

/// A section ended: wake the sleepers if the epoch moved since they were
/// last woken. One atomic load while nobody sleeps.
pub(crate) fn section_ended() {
    if SLEEPERS.load(Ordering::SeqCst) == 0 {
        return;
    }
    let now = lock_release_epoch();
    if WOKEN_AT.swap(now, Ordering::SeqCst) != now {
        wake_all();
    }
}

/// Wake every sleeper to look at its connection again (a cancel, a
/// terminate, a shutdown).
pub(crate) fn wake_all() {
    drop(GATE.lock().unwrap_or_else(PoisonError::into_inner));
    WAKE.notify_all();
}

fn interrupted(cancel: CancelToken<'_>) -> bool {
    cancel.flag_raised() || crate::conn_interrupted()
}

/// The statement's try found its lock taken: sleep until it may try again
/// (`Ok`), not past `until` or the statement's deadline. `Err(Cancelled)`
/// when the connection was cancelled or terminated, or `statement_timeout`
/// ran out; the caller reports it as a failed wait.
pub(crate) fn lock_wait(
    until: Option<Instant>,
    cancel: CancelToken<'_>,
) -> Result<(), EngineError> {
    let from = Instant::now();
    let mut end = from + UNANNOUNCED;
    if let Some(u) = until {
        end = end.min(u);
    }
    if let Some(us) = cancel.micros_left() {
        end = end.min(from + Duration::from_micros(us));
    }
    let seen = SEEN.with(Cell::get);
    SLEEPERS.fetch_add(1, Ordering::SeqCst);
    let mut gate = GATE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut epoch = lock_release_epoch();
    while epoch == seen && !interrupted(cancel) {
        let now = Instant::now();
        if now >= end {
            break;
        }
        gate = WAKE
            .wait_timeout(gate, end - now)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        epoch = lock_release_epoch();
    }
    drop(gate);
    SLEEPERS.fetch_sub(1, Ordering::SeqCst);
    // a next wait with no section in between (none should) still sleeps
    SEEN.with(|c| c.set(epoch));
    let slept = u64::try_from(from.elapsed().as_micros()).unwrap_or(u64::MAX);
    LOCK_WAIT_RETRIES.fetch_add(1, Ordering::Relaxed);
    LOCK_WAIT_SLEEP_US.fetch_add(slept, Ordering::Relaxed);
    if interrupted(cancel) || cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    Ok(())
}
