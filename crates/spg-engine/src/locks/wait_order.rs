//! The wait-for graph and the order in which its waiters began waiting.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use super::{LockOutcome, LockTable};

#[derive(Debug, Default, Clone)]
pub(super) struct WaitEdges {
    pub(super) blockers: BTreeSet<u64>,
    kind: WaitKind,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum WaitKind {
    #[default]
    Transaction,
    OtherLock,
}

impl LockTable {
    /// A replayed statement is behind every client: it cannot fail, so the
    /// client in its way is a cycle's victim.
    fn start_waiting(&mut self, waiter: u64) {
        if crate::replay_mode::active() {
            self.wait_order.insert(waiter, u64::MAX);
        } else if !self.wait_order.contains_key(&waiter) {
            self.wait_order.insert(waiter, self.next_wait);
            self.next_wait += 1;
        }
    }

    pub(super) fn stop_waiting(&mut self, waiter: u64) {
        self.wait_for.remove(&waiter);
        self.wait_order.remove(&waiter);
    }

    /// The member of `cycle` that began to wait first.
    fn longest_waiting(&self, cycle: &[u64], fallback: u64) -> u64 {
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

    /// 8.0.3 — park `waiter` behind whole transactions rather than a
    /// row: the ones holding an uncommitted key it wants to write.
    ///
    /// PG makes a writer that meets another transaction's in-progress unique key wait for that
    /// transaction to end, and the wait is a wait-for edge like any other — two transactions each
    /// inserting the key the other already holds is a deadlock, and PG names a victim. The same
    /// graph, so the same detector sees both kinds of cycle, including one that mixes a row lock
    /// with a key.
    pub fn wait_on_versions(&mut self, waiter: u64, blockers: &[u64]) -> LockOutcome {
        self.add_wait(waiter, blockers, WaitKind::Transaction)
            .unwrap_or_else(|| LockOutcome::WouldBlock {
                on: blockers.to_vec(),
            })
    }

    pub(crate) fn wait_on_locks(&mut self, waiter: u64, blockers: &[u64]) -> LockOutcome {
        self.add_wait(waiter, blockers, WaitKind::OtherLock)
            .unwrap_or_else(|| LockOutcome::WouldBlock {
                on: blockers.to_vec(),
            })
    }

    pub(super) fn add_wait(
        &mut self,
        waiter: u64,
        blockers: &[u64],
        kind: WaitKind,
    ) -> Option<LockOutcome> {
        self.start_waiting(waiter);
        let edges = self.wait_for.entry(waiter).or_default();
        edges.kind = kind;
        for &b in blockers {
            if b != waiter {
                edges.blockers.insert(b);
            }
        }
        let cycle = self.find_cycle(waiter)?;
        let victim = self.longest_waiting(&cycle, waiter);
        crate::lock_waits::note_release(); // a parked victim must try again to learn it
        Some(LockOutcome::Deadlock { victim })
    }

    /// 8.0.3 — `waiter` is no longer blocked: drop its wait-for edges, or a later wait could close
    /// a cycle that no longer exists. (Its place in the wait order stays: each try of a statement
    /// clears its edges before it waits again, and it has waited since its first.)
    pub fn clear_wait(&mut self, waiter: u64) {
        self.wait_for.remove(&waiter);
    }

    /// The cycle in edge order, starting at the waiter reporting it.
    fn find_cycle(&self, start: u64) -> Option<Vec<u64>> {
        let mut path = alloc::vec![start];
        let mut on_path = BTreeSet::new();
        self.dfs_cycle(start, start, &mut on_path, &mut path)
            .then_some(path)
    }

    fn dfs_cycle(
        &self,
        start: u64,
        node: u64,
        on_path: &mut BTreeSet<u64>,
        path: &mut Vec<u64>,
    ) -> bool {
        on_path.insert(node);
        if let Some(edges) = self.wait_for.get(&node) {
            for &next in &edges.blockers {
                if next == start {
                    return true;
                }
                if !on_path.contains(&next) {
                    path.push(next);
                    if self.dfs_cycle(start, next, on_path, path) {
                        return true;
                    }
                    path.pop();
                }
            }
        }
        on_path.remove(&node);
        false
    }

    /// DETAIL for a cycle of transaction waits uses ShareLock on each xid.
    pub(crate) fn transaction_wait_cycle(&self, waiter: u64) -> Option<Vec<u64>> {
        let cycle = self.find_cycle(waiter)?;
        cycle
            .iter()
            .all(|node| self.wait_for[node].kind == WaitKind::Transaction)
            .then_some(cycle)
    }
}
