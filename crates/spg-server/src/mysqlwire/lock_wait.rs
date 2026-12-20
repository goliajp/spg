//! A statement that finds its lock taken is tried again until the lock is free, its wait runs
//! out (1205: the session's `innodb_lock_wait_timeout` for a row, `lock_wait_timeout` for a
//! table, as in MySQL 9.7.4) or `KILL QUERY` stops it (1317). A table lock taken by `LOCK
//! TABLES` can be waited for up to `lock_wait_timeout`, a year by default. Between tries it
//! sleeps until a lock is released (`crate::lock_wake`), and `KILL QUERY` or `KILL` ends the
//! sleep at once, as in MySQL.

use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use spg_engine::CancelToken;
use spg_engine::lock_waits::mysql::NamedLockWaits;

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
    named: NamedLockWaits,
}

impl<'a> LockWait<'a> {
    /// A statement begins: a `KILL QUERY` that came while the connection
    /// was idle is forgotten.
    pub(super) fn begin(conn: &'a ConnState) -> Self {
        conn.cancel_flag.store(false, Ordering::Relaxed);
        Self {
            conn,
            from: Instant::now(),
            named: NamedLockWaits::begin(),
        }
    }

    /// The connection's cancel flag, which `pg_cancel_backend` raises while
    /// `sql` runs (`KILL QUERY` only reaches lock waits). None for BEGIN,
    /// COMMIT, ROLLBACK and SET, which a cancel at their start would leave
    /// half done.
    pub(super) fn token(&self, sql: &str) -> CancelToken<'a> {
        if super::is_tx_control(sql) {
            CancelToken::none()
        } else {
            CancelToken::from_flag(&self.conn.cancel_flag)
        }
    }

    /// The statement found its lock taken: `Ok` once it may try again, or
    /// the error it ends with.
    pub(super) fn again(
        &mut self,
        state: &Arc<ServerState>,
        tx: spg_engine::TxId,
    ) -> Result<(), spg_engine::EngineError> {
        let e = match self.named.take_pending() {
            Some(wait) => {
                if self.conn.sock.as_ref().is_some_and(peer_closed) {
                    self.conn.terminate.store(true, Ordering::Relaxed);
                }
                self.wait_until(wait.until)
            }
            None => self.wait_for_table_or_row(state),
        };
        e.map_err(|e| crate::failed_wait(state, tx, e))
    }

    fn wait_for_table_or_row(&self, state: &ServerState) -> Result<(), spg_engine::EngineError> {
        let secs = crate::handles::local(state).map_or(50, |e| e.mysql_lock_wait_timeout_secs());
        let until = self.from + Duration::from_secs(secs);
        if self.conn.cancel_flag.swap(false, Ordering::Relaxed) {
            return Err(spg_engine::EngineError::Cancelled);
        }
        if Instant::now() >= until {
            return Err(spg_engine::EngineError::Unsupported(
                "canceling statement due to lock timeout".into(),
            ));
        }
        self.wait_until(Some(until))
    }

    fn wait_until(&self, until: Option<Instant>) -> Result<(), spg_engine::EngineError> {
        let flag = &self.conn.cancel_flag;
        let result = crate::lock_wait(until, CancelToken::from_flag(flag));
        if result.is_err() {
            flag.store(false, Ordering::Relaxed);
        }
        result
    }
}

#[allow(unsafe_code)]
fn peer_closed(sock: &std::net::TcpStream) -> bool {
    let mut byte = 0u8;
    // SAFETY: the borrowed socket keeps its descriptor open and the buffer has one writable byte
    let received = unsafe {
        libc::recv(
            sock.as_raw_fd(),
            (&raw mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    received == 0
        || received < 0
            && matches!(
                std::io::Error::last_os_error().kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            )
}
