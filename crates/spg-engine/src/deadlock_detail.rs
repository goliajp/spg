//! A deadlock's DETAIL, as PostgreSQL 18.6 writes it: from the transaction
//! it aborts round the cycle, each backend, the transaction it waits for
//! and the backend that holds it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::row_header::{RelId, RowId};

use crate::{Engine, EngineError};

impl Engine {
    /// The deadlock this statement lost, its DETAIL kept for the host.
    pub(crate) fn deadlock(&self) -> EngineError {
        *self.deadlock_detail.lock() = self.wait_cycle();
        EngineError::LockDeadlock
    }

    /// [`Self::deadlock`], lost waiting for a row: its CONTEXT follows the
    /// DETAIL, after `\nCONTEXT:  `.
    pub(crate) fn deadlock_on_row(&self, rel: RelId, rid: RowId, verb: &str) -> EngineError {
        let context = self.row_wait_context(rel, rid, verb);
        let detail = self.wait_cycle();
        *self.deadlock_detail.lock() = match (detail, context) {
            (Some(d), Some(c)) => Some(alloc::format!("{d}\nCONTEXT:  {c}")),
            (d, _) => d,
        };
        EngineError::LockDeadlock
    }

    /// The DETAIL of the deadlock this connection's last statement lost, once.
    pub fn take_deadlock_detail(&self) -> Option<String> {
        self.deadlock_detail.lock().take()
    }

    /// The cycle of row and key waits through this session; `None` when it
    /// does not close through them (a table lock's wait is not noted).
    fn wait_cycle(&self) -> Option<String> {
        let waits = self.shared.waits.lock();
        let me = self.session_id();
        let holder = |xid: u64| {
            (waits.iter())
                .find(|(_, w)| w.own == Some(xid) || w.node == xid)
                .map(|(s, _)| *s)
        };
        let mut lines = Vec::new();
        let mut at = me;
        for _ in 0..waits.len() {
            let w = waits.get(&at)?;
            let (xid, by) = w.on.iter().find_map(|x| Some((*x, holder(*x)?)))?;
            lines.push(alloc::format!(
                "Process {at} waits for ShareLock on transaction {xid}; blocked by process {by}."
            ));
            if by == me {
                return Some(lines.join("\n"));
            }
            at = by;
        }
        None
    }
}
