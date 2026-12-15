//! 9.2.0 — a DO or CALL that failed after a COMMIT in its body: logged as
//! the COMMIT it kept its work to (a `u32`), the counters it drew past it
//! (a `u32` length, then `Engine::routine_commits_kept`'s bytes), then its
//! SQL. Replay runs the statement only to that COMMIT.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use spg_engine::{EngineError, QueryResult};

use crate::session_record::Kind;
use crate::{Database, WalTicket, encode_v6_framed, wall_clock_micros};

pub(crate) const RECORD: u8 = 0x14;

type Limit = Option<(u32, Vec<u8>)>;

/// A record's COMMIT to stop at and counters, when it is one of these, and its SQL.
pub(crate) fn split(tag: u8, payload: &[u8], at: usize) -> Result<(Limit, &[u8]), String> {
    if tag != RECORD {
        return Ok((None, payload));
    }
    let short = || format!("short kept-commits record at offset {at}");
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("four bytes"));
    let (k, rest) = payload.split_at_checked(4).ok_or_else(short)?;
    let (n, rest) = rest.split_at_checked(4).ok_or_else(short)?;
    let (counters, sql) = rest.split_at_checked(word(n) as usize).ok_or_else(short)?;
    Ok((Some((word(k), counters.to_vec())), sql))
}

impl Database {
    /// A statement that failed: one that kept COMMITs is logged with them,
    /// and made durable now, as it answers its error with no ticket to wait on.
    pub(crate) fn failed(&mut self, sql: &str, e: EngineError) -> Result<QueryResult, EngineError> {
        self.forget_ended_tx();
        let Some((k, counters)) = self.engine.routine_commits_kept() else {
            return Err(e);
        };
        let mut payload = k.to_le_bytes().to_vec();
        payload.extend_from_slice(
            &u32::try_from(counters.len())
                .expect("< 4 GiB")
                .to_le_bytes(),
        );
        payload.extend_from_slice(counters);
        payload.extend_from_slice(sql.as_bytes());
        if let Some(p) = self.persistence.as_mut() {
            let lsn = self.commit_lsn.fetch_add(1, Ordering::SeqCst) + 1;
            let at = wall_clock_micros();
            let mut record = self.session_log.framed(Kind::Verbatim, lsn - 1, lsn, at);
            record.extend(encode_v6_framed(RECORD, &payload, lsn - 1, lsn, at));
            let (group, seq) = (Arc::clone(&p.wal), p.wal.enqueue(&record));
            WalTicket { group, seq }.wait()?;
        }
        Err(e)
    }
}
