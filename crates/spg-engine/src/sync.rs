//! 9.2.0 — the lock the engine's shared state sits behind.
//!
//! State that more than one connection's engine handle reads and writes
//! (row locks, statistics, notifications) lives in [`crate::Shared`], each
//! piece behind its own [`Lock`]. A hosted build takes a
//! `std::sync::Mutex`, which parks a waiter; a `no_std` build has no
//! scheduler to park on and spins (`spin::Mutex`).

#[cfg(feature = "std")]
extern crate std;

/// A value one holder at a time may read or write.
#[derive(Default)]
pub(crate) struct Lock<T> {
    #[cfg(feature = "std")]
    inner: std::sync::Mutex<T>,
    #[cfg(not(feature = "std"))]
    inner: spin::Mutex<T>,
}

impl<T> Lock<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            #[cfg(feature = "std")]
            inner: std::sync::Mutex::new(value),
            #[cfg(not(feature = "std"))]
            inner: spin::Mutex::new(value),
        }
    }

    /// The value, held until the guard drops.
    ///
    /// A panic while another holder had it leaves the value as that
    /// holder left it, and the engine goes on using it: every statement
    /// runs behind the engine's panic firewall
    /// (`Engine::catch_stmt_panic`), which rolls the statement's
    /// transaction back and releases what it held, so what these locks
    /// guard is consistent again by the time anyone else asks.
    #[cfg(feature = "std")]
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The value, held until the guard drops.
    #[cfg(not(feature = "std"))]
    pub(crate) fn lock(&self) -> spin::MutexGuard<'_, T> {
        self.inner.lock()
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for Lock<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (*self.lock()).fmt(f)
    }
}
