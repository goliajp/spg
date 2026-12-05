//! Taking the world alone for background maintenance.
//!
//! `WorldLock::write` counts itself as a waiting writer, and a waiting
//! writer keeps new readers out. A maintenance tick waiting that way
//! behind one long read stops every new statement on the server until the
//! read ends. A tick that cannot get in only runs later, so it waits
//! without being counted, and gives up after its patience.

extern crate std;

use alloc::sync::Arc;
use std::time::{Duration, Instant};

use super::{World, WorldLock};

impl WorldLock {
    /// Take the world alone at a moment no one holds or awaits it, waiting
    /// at most `patience` for one; `None` when none came. New readers and
    /// writers go ahead of this wait.
    pub(crate) fn write_when_idle(&self, patience: Duration) -> Option<Arc<World>> {
        let deadline = Instant::now() + patience;
        let mut st = self.state();
        while st.writer || st.readers > 0 || st.writers_waiting > 0 {
            let left = deadline.checked_duration_since(Instant::now())?;
            st.sleepers += 1;
            let (next, _) = self
                .changed
                .wait_timeout(st, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st = next;
            st.sleepers -= 1;
        }
        Some(self.take_alone(st))
    }
}
