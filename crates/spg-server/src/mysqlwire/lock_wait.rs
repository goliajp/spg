//! A statement that finds its lock taken is tried again until the lock is free, its wait runs
//! out (1205: the session's `innodb_lock_wait_timeout` for a row, `lock_wait_timeout` for a
//! table, as in MySQL 9.7.4) or `KILL QUERY` stops it (1317). A table lock taken by `LOCK
//! TABLES` can be waited for up to `lock_wait_timeout`, a year by default. Between tries it
//! sleeps until a lock is released (`crate::lock_wake`), and `KILL QUERY` or `KILL` ends the
//! sleep at once, as in MySQL.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::{ConnState, ServerState};

/// Another connection's `KILL` named this one: the statement it stopped gets
/// no reply. One that killed itself is told so (1927).
pub(super) fn killed(conn: &ConnState, e: &spg_engine::EngineError) -> bool {
    conn.terminate.load(Ordering::Relaxed)
        && !matches!(e, spg_engine::EngineError::ConnectionKilled)
}

pub(super) struct LockWait<'a> {
    conn: &'a ConnState,
    from: Instant,
}

impl<'a> LockWait<'a> {
    /// A statement begins: a `KILL QUERY` that came while the connection
    /// was idle is forgotten.
    pub(super) fn begin(conn: &'a ConnState) -> Self {
        conn.cancel_flag.store(false, Ordering::Relaxed);
        Self {
            conn,
            from: Instant::now(),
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
        let until = self.from + Duration::from_secs(secs);
        let flag = &self.conn.cancel_flag;
        let e = if flag.swap(false, Ordering::Relaxed) {
            spg_engine::EngineError::Cancelled
        } else if Instant::now() >= until {
            spg_engine::EngineError::Unsupported("canceling statement due to lock timeout".into())
        } else {
            match crate::lock_wait(Some(until), spg_engine::CancelToken::from_flag(flag)) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    flag.store(false, Ordering::Relaxed);
                    e
                }
            }
        };
        Err(crate::failed_wait(state, tx, e))
    }
}
