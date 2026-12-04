//! A statement that finds its lock taken is tried again until the lock is free, its wait runs
//! out (1205: the session's `innodb_lock_wait_timeout` for a row, `lock_wait_timeout` for a
//! table, as in MySQL 9.7.4) or `KILL QUERY` stops it (1317). A table lock taken by `LOCK
//! TABLES` can be waited for up to `lock_wait_timeout`, a year by default.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::{ConnState, ServerState};

pub(super) struct LockWait<'a> {
    conn: &'a ConnState,
    from: Instant,
    tries: u32,
}

impl<'a> LockWait<'a> {
    /// A statement begins: a `KILL QUERY` that came while the connection
    /// was idle is forgotten.
    pub(super) fn begin(conn: &'a ConnState) -> Self {
        conn.cancel_flag.store(false, Ordering::Relaxed);
        Self {
            conn,
            from: Instant::now(),
            tries: 0,
        }
    }

    /// The statement found its lock taken: `Ok` once it may try again, or
    /// the error it ends with.
    pub(super) fn again(
        &mut self,
        state: &Arc<ServerState>,
        tx: spg_engine::TxId,
    ) -> Result<(), spg_engine::EngineError> {
        let secs = crate::handles::local(state).map_or(50, |e| e.mysql_lock_wait_timeout_secs());
        let e = if self.conn.cancel_flag.swap(false, Ordering::Relaxed) {
            spg_engine::EngineError::Cancelled
        } else if self.from.elapsed() >= Duration::from_secs(secs) {
            spg_engine::EngineError::Unsupported("canceling statement due to lock timeout".into())
        } else {
            crate::lock_wait_backoff(self.tries);
            self.tries += 1;
            return Ok(());
        };
        Err(crate::failed_wait(state, tx, e))
    }
}
