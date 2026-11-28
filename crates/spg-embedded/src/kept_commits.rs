//! 9.2.0 — a DO or CALL that failed after a COMMIT in its body: logged as
//! the COMMIT it kept its work to (a `u32`), then its SQL. Replay runs the
//! statement only to that COMMIT.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use spg_engine::{EngineError, QueryResult};

use crate::{Database, WalTicket, encode_v6_framed, wall_clock_micros};

pub(crate) const RECORD: u8 = 0x14;

/// A record's COMMIT to stop at, when it is one of these, and its SQL.
pub(crate) fn split(tag: u8, payload: &[u8], at: usize) -> Result<(Option<u32>, &[u8]), String> {
    if tag != RECORD {
        return Ok((None, payload));
    }
    let (k, sql) = (payload.split_at_checked(4))
        .ok_or_else(|| format!("short kept-commits record at offset {at}"))?;
    Ok((
        Some(u32::from_le_bytes(k.try_into().expect("four bytes"))),
        sql,
    ))
}

impl Database {
    /// A statement that failed: one that kept COMMITs is logged with them,
    /// and made durable now, as it answers its error with no ticket to wait on.
    pub(crate) fn failed(&mut self, sql: &str, e: EngineError) -> Result<QueryResult, EngineError> {
        self.forget_ended_tx();
        if let (Some(k), Some(p)) = (
            self.engine.routine_commits_kept(),
            self.persistence.as_mut(),
        ) {
            let lsn = self.commit_lsn.fetch_add(1, Ordering::SeqCst) + 1;
            let mut payload = k.to_le_bytes().to_vec();
            payload.extend_from_slice(sql.as_bytes());
            let record = encode_v6_framed(RECORD, &payload, lsn - 1, lsn, wall_clock_micros());
            let (group, seq) = (Arc::clone(&p.wal), p.wal.enqueue(&record));
            WalTicket { group, seq }.wait()?;
        }
        Err(e)
    }
}
