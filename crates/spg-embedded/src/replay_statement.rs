//! 9.2.0 — replaying one statement the WAL logged: which release logged
//! it, how it runs, and what a failure does.
//!
//! The WAL names the release writing it with a `VERSION` record, written
//! when a database opens and at the head of each chunk a checkpoint
//! starts. A chunk's records before one were written by a release before
//! 9.2.0. Such a release ran some statements otherwise than this one (a
//! call of a built-in's name went to the built-in) and refused less: what
//! it logged replays as it ran there, and a statement of its that still
//! fails stops the open instead of being skipped, which would lose rows it
//! told its caller were committed. A statement this release logged that
//! fails is quarantined, as it always was.

use std::path::Path;

use spg_engine::{Engine, EngineError, QueryResult, StatementInputs};

use crate::session_record::{Kind, Part, Replaying, SESSION_READS};
use crate::split::split_statements_in;
use crate::{encode_v6_framed, wall_clock_micros};

/// The record type; the payload is the version, as text. It takes no LSN
/// of its own.
pub(crate) const VERSION: u8 = 0x15;

pub(crate) fn version(lsn: u64) -> Vec<u8> {
    let v = env!("CARGO_PKG_VERSION").as_bytes();
    encode_v6_framed(VERSION, v, lsn, lsn, wall_clock_micros())
}

/// The record in front of a statement logged as text: what it drew on
/// besides its text (`StatementInputs::encode`), the type and payload the
/// server writes for it. Without it a replayed `now()`, `random()` or
/// `clock_timestamp()` answers the moment and state of the replay.
pub(crate) const INPUTS: u8 = 0x05;
pub(crate) type ClockReads = (StatementInputs, Vec<i64>);

/// The inputs record for the statement running now, framed as the
/// statement's own record at `lsn` will be; empty when no clock runs.
pub(crate) fn inputs(prev_lsn: u64, lsn: u64, at: i64) -> Vec<u8> {
    let mut framed = StatementInputs::recorded()
        .map(|p| encode_v6_framed(INPUTS, &p, prev_lsn, lsn, at))
        .unwrap_or_default();
    if let Some(reads) = spg_engine::statement_session_reads() {
        framed.extend(encode_v6_framed(SESSION_READS, &reads, prev_lsn, lsn, at));
    }
    framed
}

/// An inputs record's payload read back.
pub(crate) fn decode_inputs(payload: &[u8], at: usize) -> Result<ClockReads, String> {
    StatementInputs::decode(payload).ok_or_else(|| {
        format!(
            "WAL statement inputs at offset {at} has {}-byte payload",
            payload.len()
        )
    })
}

/// Run the parts of one logged text, each in its session, as [`run`] runs
/// a statement. One that fails is quarantined, or, logged by a release
/// before 9.2.0, stops the open.
pub(crate) fn run_parts(
    engine: &mut Engine,
    session: &mut Replaying,
    parts: &[Part<'_>],
    older: bool,
    mut drew: Option<ClockReads>,
    offset: usize,
    quarantine: &mut Vec<QuarantinedStmt>,
) -> Result<(), String> {
    for part in parts {
        let lexing = session.enter(engine, part);
        let mut reads = part.reads;
        for stmt in split_statements_in(part.sql, lexing) {
            let inputs = (drew.take(), core::mem::take(&mut reads));
            if let Err(e) = run(engine, stmt, older, part.kind, inputs) {
                if older {
                    return Err(refusal(stmt, offset, &e));
                }
                quarantine.push(QuarantinedStmt {
                    offset,
                    sql: stmt.to_string(),
                    error: format!("{e:?}"),
                    message: e.to_string(),
                });
            }
        }
        session.leave(engine, older);
    }
    Ok(())
}

/// Run `stmt` as recovery does: it committed where it first ran, perhaps
/// under a build that refused less; with `older`, one before 9.2.0; with
/// `inputs`, on the clock and random state it first drew on; a `Printed`
/// one read as the printer wrote it.
pub(crate) fn run(
    engine: &mut Engine,
    stmt: &str,
    older: bool,
    kind: Kind,
    inputs: (Option<ClockReads>, &[u8]),
) -> Result<QueryResult, EngineError> {
    engine.replay_as_older_release(older);
    let outcome = spg_engine::replaying_committed(|| match kind {
        Kind::Printed => spg_engine::reading_printed(|| execute(engine, stmt, inputs)),
        Kind::Verbatim => execute(engine, stmt, inputs),
    });
    engine.replay_as_older_release(false);
    outcome
}

/// Run `stmt`, with `inputs` on the clock and random state it first drew on.
pub(crate) fn execute(
    engine: &mut Engine,
    stmt: &str,
    (inputs, reads): (Option<ClockReads>, &[u8]),
) -> Result<QueryResult, EngineError> {
    spg_engine::with_replayed_session_reads(reads, || match inputs {
        Some((inputs, wall)) => {
            spg_engine::replay_wall_readings(wall);
            engine.replay_statement(inputs, stmt)
        }
        None => engine.execute(stmt),
    })
    .map_err(EngineError::Storage)?
}

/// What stops an open at an older release's statement that fails here.
pub(crate) fn refusal(stmt: &str, offset: usize, e: &EngineError) -> String {
    format!(
        "WAL replay stopped at offset {offset}: {stmt:?}, written by a release before 9.2.0, \
         fails on this one: {e}. Nothing was changed; open the database with the release that \
         wrote it, checkpoint, then upgrade"
    )
}

/// v7.30.1 (mailrs round-24 ask 2) — one statement that failed to
/// re-apply during boot replay. Kept for forensics in a
/// `quarantine-*.log` beside the WAL chunks; the boot continues.
pub(crate) struct QuarantinedStmt {
    pub(crate) offset: usize,
    pub(crate) sql: String,
    /// The refusal as the `quarantine-*.log` has always written it (`Debug`).
    pub(crate) error: String,
    /// The refusal as `spg_wal_quarantine` shows it, the server's wording.
    pub(crate) message: String,
}

impl QuarantinedStmt {
    pub(crate) fn line(&self) -> String {
        format!(
            "offset {}: {}\n  rejected: {}\n",
            self.offset, self.sql, self.error
        )
    }
}

/// Note the statements `chunk` had rejected in the engine, where
/// `spg_wal_quarantine` lists them.
pub(crate) fn note(engine: &Engine, chunk: &Path, quarantined: &[QuarantinedStmt]) {
    let file = chunk.display().to_string();
    for q in quarantined {
        engine.note_quarantined_statement(Some(&file), q.offset as u64, &q.sql, &q.message);
    }
}

/// Persist the rejected statements beside the WAL chunks for forensics
/// and say so loudly; the open continues with every other record applied.
pub(crate) fn write_quarantine(wal_dir: &Path, quarantined: &[QuarantinedStmt]) {
    if quarantined.is_empty() {
        return;
    }
    let mut body = String::new();
    for q in quarantined {
        body.push_str(&q.line());
    }
    let qpath = wal_dir.join(format!(
        "quarantine-{:016x}.log",
        wall_clock_micros().max(0) as u64
    ));
    match std::fs::write(&qpath, &body) {
        Ok(()) => eprintln!(
            "spg-embedded: WAL replay quarantined {} statement(s) — boot continues; \
             forensics at {}",
            quarantined.len(),
            qpath.display()
        ),
        Err(e) => eprintln!(
            "spg-embedded: WAL replay quarantined {} statement(s) — boot continues; \
             quarantine file write FAILED ({e}), entries follow:\n{body}",
            quarantined.len()
        ),
    }
}
