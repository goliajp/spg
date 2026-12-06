//! A deadlock's DETAIL, as PostgreSQL 18.6 writes it: from the transaction
//! it aborts round the cycle, each backend, the transaction it waits for
//! and the backend that holds it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::row_header::{RelId, RowId};

use crate::locks::{LockOutcome, LockTable};
use crate::{Engine, EngineError};

impl Engine {
    /// Relation locks do not have transaction-wait diagnostics.
    pub(crate) fn deadlock(&self) -> EngineError {
        *self.deadlock_detail.lock() = None;
        EngineError::LockDeadlock
    }

    /// Read the cycle before releasing the lock table. Another backend
    /// can register a wait in the graph before publishing its catalog note.
    pub(crate) fn capture_transaction_deadlock(
        &self,
        locks: &LockTable,
        outcome: &LockOutcome,
        waiter: u64,
    ) {
        if matches!(outcome, LockOutcome::Deadlock { victim } if *victim == waiter) {
            *self.deadlock_detail.lock() = locks
                .transaction_wait_cycle(waiter)
                .and_then(|cycle| self.transaction_wait_detail(&cycle));
        }
    }

    pub(crate) fn deadlock_on_row(&self, rel: RelId, rid: RowId, verb: &str) -> EngineError {
        if let Some(context) = self.row_wait_context(rel, rid, verb)
            && let Some(detail) = &mut *self.deadlock_detail.lock()
        {
            use core::fmt::Write;
            let _ = write!(detail, "\nCONTEXT:  {context}");
        }
        EngineError::LockDeadlock
    }

    /// The DETAIL of the deadlock this connection's last statement lost, once.
    pub fn take_deadlock_detail(&self) -> Option<String> {
        self.deadlock_detail.lock().take()
    }

    fn transaction_wait_detail(&self, cycle: &[u64]) -> Option<String> {
        let mut owner = self.session_id();
        let lines = cycle
            .iter()
            .cycle()
            .skip(1)
            .take(cycle.len())
            .map(|&xid| {
                let blocker = Self::holder_of(&self.shared, xid)?;
                let line = alloc::format!(
                    "Process {owner} waits for ShareLock on transaction {xid}; blocked by process {blocker}."
                );
                owner = blocker;
                Some(line)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locks::{LockMode, WaitPolicy};

    #[test]
    fn row_deadlock_detail_uses_the_cycle_before_wait_notes_are_published() {
        let mut engine = Engine::new();
        engine.set_current_session(11);
        let victim = engine.begin_writer_version();
        engine.set_current_session(22);
        let peer = engine.begin_writer_version();
        let rel = RelId(1);
        let first_row = RowId(1);
        let second_row = RowId(2);
        let mode = LockMode::Exclusive;
        {
            let mut locks = engine.shared.locks.lock();
            assert_eq!(
                locks.acquire(rel, first_row, mode, victim, WaitPolicy::Wait),
                LockOutcome::Granted
            );
            assert_eq!(
                locks.acquire(rel, second_row, mode, peer, WaitPolicy::Wait),
                LockOutcome::Granted
            );
            assert!(matches!(
                locks.acquire(rel, second_row, mode, victim, WaitPolicy::Wait),
                LockOutcome::WouldBlock { .. }
            ));
            assert_eq!(
                locks.acquire(rel, first_row, mode, peer, WaitPolicy::Wait),
                LockOutcome::Deadlock { victim }
            );
        }
        engine.set_current_session(11);
        assert!(matches!(
            engine.lock_dml_rows(rel, &[second_row], mode, victim),
            Err(EngineError::LockDeadlock)
        ));
        assert_eq!(
            engine.take_deadlock_detail(),
            Some(alloc::format!(
                "Process 11 waits for ShareLock on transaction {peer}; blocked by process 22.\n\
                 Process 22 waits for ShareLock on transaction {victim}; blocked by process 11."
            ))
        );
    }
}
