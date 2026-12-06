//! When each waiter began to wait, so a deadlock aborts the one that has
//! waited longest, as PostgreSQL's does.

use super::LockTable;

impl LockTable {
    pub(super) fn start_waiting(&mut self, waiter: u64) {
        if !self.wait_order.contains_key(&waiter) {
            self.wait_order.insert(waiter, self.next_wait);
            self.next_wait += 1;
        }
    }

    pub(super) fn stop_waiting(&mut self, waiter: u64) {
        self.wait_for.remove(&waiter);
        self.wait_order.remove(&waiter);
    }

    /// The member of `cycle` that began to wait first.
    pub(super) fn longest_waiting(&self, cycle: &[u64], fallback: u64) -> u64 {
        cycle
            .iter()
            .copied()
            .min_by_key(|v| self.wait_order.get(v).copied().unwrap_or(u64::MAX))
            .unwrap_or(fallback)
    }

    /// The transactions `waiter` waits for.
    pub(crate) fn blockers_of(&self, waiter: u64) -> alloc::vec::Vec<u64> {
        self.wait_for
            .get(&waiter)
            .map(|edges| edges.blockers.iter().copied().collect())
            .unwrap_or_default()
    }
}
