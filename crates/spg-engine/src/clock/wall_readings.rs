//! The readings of the wall clock a statement took (`clock_timestamp()`),
//! so that recovery, which runs the statement again, gives it the same
//! ones. Recovery answered the statement's start instead, and a value a
//! committed row held moved by the time the statement had been running.

#[cfg(feature = "std")]
mod imp {
    extern crate std;

    use alloc::collections::VecDeque;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    enum Mode {
        Record(Vec<i64>),
        Replay(VecDeque<i64>),
    }

    std::thread_local! {
        static MODE: RefCell<Mode> = const { RefCell::new(Mode::Record(Vec::new())) };
        static PENDING: RefCell<Option<Vec<i64>>> = const { RefCell::new(None) };
    }

    pub(crate) fn read(clock: crate::ClockFn) -> i64 {
        MODE.with(|m| match &mut *m.borrow_mut() {
            Mode::Record(seen) => {
                let v = clock();
                seen.push(v);
                v
            }
            // a statement that reads more than it did the first time
            // cannot, as it ran the same way; the clock is the answer then
            Mode::Replay(queue) => queue.pop_front().unwrap_or_else(clock),
        })
    }

    pub(crate) fn begin() {
        let pending = PENDING.with(|p| p.borrow_mut().take());
        MODE.with(|m| {
            *m.borrow_mut() = match pending {
                Some(r) => Mode::Replay(r.into()),
                None => Mode::Record(Vec::new()),
            };
        });
    }

    /// Forget what was read, unless it is being replayed.
    pub(crate) fn renew() {
        MODE.with(|m| {
            if let Mode::Record(seen) = &mut *m.borrow_mut() {
                seen.clear();
            }
        });
    }

    pub fn statement_wall_readings() -> Vec<i64> {
        MODE.with(|m| match &*m.borrow() {
            Mode::Record(seen) => seen.clone(),
            Mode::Replay(_) => Vec::new(),
        })
    }

    pub fn replay_wall_readings(readings: Vec<i64>) {
        PENDING.with(|p| *p.borrow_mut() = Some(readings));
    }
}

#[cfg(not(feature = "std"))]
mod imp {
    use alloc::vec::Vec;

    pub(crate) fn read(clock: crate::ClockFn) -> i64 {
        clock()
    }

    pub(crate) fn begin() {}

    pub(crate) fn renew() {}

    pub fn statement_wall_readings() -> Vec<i64> {
        Vec::new()
    }

    pub fn replay_wall_readings(_readings: Vec<i64>) {}
}

/// Give the next statement replayed on this thread the wall-clock
/// readings it took when it first ran.
pub use imp::replay_wall_readings;
/// The wall-clock readings the running statement has taken, for a host
/// that logs statements as text to record with it.
pub use imp::statement_wall_readings;
pub(crate) use imp::{begin, read, renew};
