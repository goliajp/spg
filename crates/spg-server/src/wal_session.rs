//! 9.2.0 — whose statement a WAL record is, and in which transaction.
//!
//! The WAL records SQL text, and recovery ran it on ONE session in file
//! order. That is the original execution only when there was one
//! connection. Measured on the published 9.1.0, each with a `kill -9`
//! and a restart:
//!
//! ```text
//!   A: BEGIN; INSERT 1   B: BEGIN; INSERT 2; ROLLBACK   A: COMMIT
//!     before 1   after —     B's ROLLBACK, replayed, took A's row
//!   A: BEGIN; INSERT 1 (never committed)   B: BEGIN; INSERT 2; COMMIT
//!     before 2   after 1 2   B's COMMIT committed A's row
//!   A: SET search_path = s1; …   B: CREATE TABLE ts
//!     before public.ts   after s1.ts
//! ```
//!
//! So every record a connection writes now says whose it is:
//!
//! * `SESSION_OPEN` — once, before the connection's first record: its
//!   session id and an image of its session (parameters from the startup
//!   packet and `ALTER ROLE/DATABASE … SET`, dialect flags).
//! * `SESSION` — before each SQL record: the session, and whether the
//!   statement ran inside that session's transaction.
//! * `SESSION_CLOSE` — when the connection goes.
//! * `RUN_START` — once per server start, after recovery: every session
//!   and transaction of the previous run ended there. Without it a
//!   transaction left open by a crash would stay open through the next
//!   run's records and collide with its writes.
//!
//! Recovery keeps one transaction per session and runs each statement in
//! its session and, when tagged so, in that transaction. A record without
//! a `SESSION` prefix — every record an older build wrote — runs on
//! session 0 outside any transaction, exactly as before.

use std::collections::{BTreeMap, BTreeSet};

use spg_engine::{Engine, SessionImage, TxId};

use crate::wal::encode_wal_v3_record;

pub(crate) const WAL_V3_TYPE_SESSION_OPEN: u8 = 0x06;
pub(crate) const WAL_V3_TYPE_SESSION: u8 = 0x07;
pub(crate) const WAL_V3_TYPE_SESSION_CLOSE: u8 = 0x08;
pub(crate) const WAL_V3_TYPE_RUN_START: u8 = 0x09;

const FLAG_MYSQL: u8 = 1;
const FLAG_BACKSLASH: u8 = 1 << 1;
const FLAG_STRICT: u8 = 1 << 2;
const FLAG_ANSI_QUOTES: u8 = 1 << 3;
const FLAG_FULL_GROUP_BY: u8 = 1 << 4;

fn push_str(out: &mut Vec<u8>, s: &str) -> std::io::Result<()> {
    let len = u32::try_from(s.len())
        .map_err(|_| std::io::Error::other("session parameter too large for the WAL"))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

/// The record that opens session `id` with `image`.
pub(crate) fn encode_session_open(id: u32, image: &SessionImage) -> std::io::Result<Vec<u8>> {
    let mut p = Vec::new();
    p.extend_from_slice(&id.to_le_bytes());
    let mut flags = 0u8;
    for (on, bit) in [
        (image.speaks_mysql, FLAG_MYSQL),
        (image.backslash_escapes, FLAG_BACKSLASH),
        (image.mysql_strict, FLAG_STRICT),
        (image.mysql_ansi_quotes, FLAG_ANSI_QUOTES),
        (image.mysql_only_full_group_by, FLAG_FULL_GROUP_BY),
    ] {
        if on {
            flags |= bit;
        }
    }
    p.push(flags);
    let n = u32::try_from(image.params.len())
        .map_err(|_| std::io::Error::other("too many session parameters for the WAL"))?;
    p.extend_from_slice(&n.to_le_bytes());
    for (k, v) in &image.params {
        push_str(&mut p, k)?;
        push_str(&mut p, v)?;
    }
    encode_wal_v3_record(WAL_V3_TYPE_SESSION_OPEN, &p)
}

/// The prefix naming the session (and whether its transaction) the next
/// SQL record ran in.
pub(crate) fn encode_session_prefix(id: u32, in_tx: bool) -> std::io::Result<Vec<u8>> {
    let mut p = Vec::with_capacity(5);
    p.extend_from_slice(&id.to_le_bytes());
    p.push(u8::from(in_tx));
    encode_wal_v3_record(WAL_V3_TYPE_SESSION, &p)
}

pub(crate) fn encode_session_close(id: u32) -> std::io::Result<Vec<u8>> {
    encode_wal_v3_record(WAL_V3_TYPE_SESSION_CLOSE, &id.to_le_bytes())
}

pub(crate) fn encode_run_start() -> std::io::Result<Vec<u8>> {
    encode_wal_v3_record(WAL_V3_TYPE_RUN_START, &[])
}

fn bad(frame_off: usize, what: &str) -> std::io::Error {
    std::io::Error::other(format!("WAL {what} at offset {frame_off} is malformed"))
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

fn decode_session_open(payload: &[u8], frame_off: usize) -> std::io::Result<(u32, SessionImage)> {
    let mut r = Reader {
        bytes: payload,
        at: 0,
    };
    let parse = |r: &mut Reader<'_>| -> Option<(u32, SessionImage)> {
        let id = r.u32()?;
        let flags = *r.take(1)?.first()?;
        let n = r.u32()?;
        let mut params = Vec::with_capacity(n as usize);
        for _ in 0..n {
            params.push((r.str()?, r.str()?));
        }
        Some((
            id,
            SessionImage {
                params,
                speaks_mysql: flags & FLAG_MYSQL != 0,
                backslash_escapes: flags & FLAG_BACKSLASH != 0,
                mysql_strict: flags & FLAG_STRICT != 0,
                mysql_ansi_quotes: flags & FLAG_ANSI_QUOTES != 0,
                mysql_only_full_group_by: flags & FLAG_FULL_GROUP_BY != 0,
            },
        ))
    };
    match parse(&mut r) {
        Some(v) if r.at == payload.len() => Ok(v),
        _ => Err(bad(frame_off, "session_open")),
    }
}

/// What applying a log does with a statement the engine rejects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ApplyMode {
    /// Recovery: say so and go on, as it always has (v7.30.1). One
    /// statement failing to replay is not a corrupt log.
    #[default]
    Quarantine,
    /// A follower: refuse, since it would diverge from its primary from
    /// there on.
    Refuse,
    /// A subscriber: go on past a duplicate the subscriber already holds
    /// (a table or row it has of its own), refuse anything else (v6.1.4).
    TolerateDuplicates,
}

/// Recovery's view of the sessions and transactions the log describes.
/// A follower applying a primary's log keeps one for as long as it
/// streams.
#[derive(Default)]
pub(crate) struct ReplayState {
    /// What a statement the engine rejects does to the stream.
    mode: ApplyMode,
    /// Added to every session id the log names. A follower serves its own
    /// clients on the same engine, numbered from the same counter as the
    /// primary's connections; without an offset the primary's session 1
    /// would set, and end, the follower's.
    session_offset: u32,
    /// What the last volatile-inputs record carried (9.0.4).
    pub(crate) volatiles: Option<(i64, u64)>,
    /// What the last `SESSION` prefix said, waiting for its statement.
    prefix: Option<(u32, bool)>,
    /// Each session's open transaction, in recovery's own slots.
    txs: BTreeMap<u32, TxId>,
    /// Sessions recovery has opened.
    sessions: BTreeSet<u32>,
}

impl ReplayState {
    /// The state a follower applies its primary's log with.
    pub(crate) fn for_follower() -> Self {
        Self::follower_boot().streaming()
    }

    /// The state a subscriber applies its publisher's transactions with:
    /// the publisher's sessions kept apart from the subscriber's own.
    pub(crate) fn for_subscriber() -> Self {
        Self {
            mode: ApplyMode::TolerateDuplicates,
            ..Self::follower_boot()
        }
    }

    /// The state a follower's own recovery replays its copy of the
    /// primary's log with: the primary's sessions kept apart from the
    /// follower's clients, as streaming keeps them, and a statement that
    /// fails quarantined as any recovery does. Streaming then takes it
    /// over with [`ReplayState::streaming`].
    pub(crate) fn follower_boot() -> Self {
        Self {
            session_offset: 0x8000_0000,
            ..Self::default()
        }
    }

    /// This state, refusing what it cannot apply from here on.
    pub(crate) fn streaming(self) -> Self {
        Self {
            mode: ApplyMode::Refuse,
            ..self
        }
    }

    fn local(&self, session: u32) -> u32 {
        session | self.session_offset
    }

    /// A non-SQL record of this module. `Ok(true)` when `tag` was one.
    pub(crate) fn dispatch(
        &mut self,
        tag: u8,
        payload: &[u8],
        frame_off: usize,
        engine: &mut Engine,
    ) -> std::io::Result<bool> {
        match tag {
            WAL_V3_TYPE_SESSION_OPEN => {
                let (id, image) = decode_session_open(payload, frame_off)?;
                let id = self.local(id);
                self.close(engine, id);
                engine.set_current_session(id);
                engine.restore_session_image(&image);
                self.sessions.insert(id);
            }
            WAL_V3_TYPE_SESSION => {
                let [a, b, c, d, t] = payload else {
                    return Err(bad(frame_off, "session prefix"));
                };
                self.prefix = Some((self.local(u32::from_le_bytes([*a, *b, *c, *d])), *t != 0));
            }
            WAL_V3_TYPE_SESSION_CLOSE => {
                let id: [u8; 4] = payload
                    .try_into()
                    .map_err(|_| bad(frame_off, "session_close"))?;
                self.close(engine, self.local(u32::from_le_bytes(id)));
            }
            WAL_V3_TYPE_RUN_START => {
                if !payload.is_empty() {
                    return Err(bad(frame_off, "run_start"));
                }
                self.finish(engine);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Apply one statement from the log. An engine REJECT is quarantined
    /// during recovery (loud stderr line, replay continues), as it always
    /// was (v7.30.1): one statement failing to replay is not a corrupt
    /// log. A follower refuses instead.
    ///
    /// `mysql` — the record says the statement was written in the MySQL
    /// dialect (v7.39.2), which it is parsed in whatever its session says.
    pub(crate) fn apply(
        &mut self,
        engine: &mut Engine,
        sql: &str,
        frame_off: usize,
        mysql: bool,
    ) -> std::io::Result<()> {
        match (self.run(engine, sql, mysql), self.mode) {
            (Ok(_), _) => Ok(()),
            (Err(e), ApplyMode::TolerateDuplicates) if is_duplicate(&e) => {
                eprintln!("spg-server: subscription tolerating apply error on {sql:?}: {e:?}");
                Ok(())
            }
            (Err(e), ApplyMode::Refuse | ApplyMode::TolerateDuplicates) => Err(
                std::io::Error::other(format!("apply rejected {sql:?} at offset {frame_off}: {e}")),
            ),
            (Err(e), ApplyMode::Quarantine) => {
                eprintln!(
                    "spg-server: WAL replay QUARANTINED statement at offset {frame_off} \
                     (boot continues): {sql:?} rejected: {e:?}"
                );
                Ok(())
            }
        }
    }

    /// Run one statement where the log says it ran.
    fn run(
        &mut self,
        engine: &mut Engine,
        sql: &str,
        mysql: bool,
    ) -> Result<spg_engine::QueryResult, spg_engine::EngineError> {
        let volatiles = self.volatiles.take();
        let tx = match self.prefix.take() {
            None => {
                engine.set_current_session(0);
                None
            }
            Some((session, in_tx)) => {
                engine.set_current_session(session);
                self.sessions.insert(session);
                in_tx.then(|| self.transaction_for(engine, session, sql))
            }
        };
        let dialect_was = engine.in_mysql_dialect();
        if mysql {
            engine.set_mysql_dialect(true);
        }
        let outcome = match (tx, volatiles) {
            (Some(tx), Some((at, random))) => engine.replay_statement_in(tx, at, random, sql),
            (Some(tx), None) => engine.execute_in(sql, tx),
            (None, Some((at, random))) => engine.replay_statement(at, random, sql),
            (None, None) => engine.execute(sql),
        };
        if mysql && !dialect_was {
            engine.set_mysql_dialect(false);
        }
        if let Some(tx) = tx
            && !engine.is_tx_open(tx)
        {
            self.txs.retain(|_, t| *t != tx);
        }
        outcome
    }

    /// The slot `session`'s transaction runs in. A `BEGIN` found with one
    /// already open is the session id reused after a crash: the old one
    /// is rolled back first. A statement found with none open belongs to
    /// a transaction whose `BEGIN` is not in the log; one is opened, so it
    /// is rolled back with everything else unless a COMMIT follows.
    fn transaction_for(&mut self, engine: &mut Engine, session: u32, sql: &str) -> TxId {
        let opens = crate::wal_tx_edge(sql) == crate::TxEdge::Opens;
        if opens && let Some(old) = self.txs.remove(&session) {
            rollback(engine, old);
        }
        let tx = *self
            .txs
            .entry(session)
            .or_insert_with(|| engine.alloc_tx_id());
        if !opens && !engine.is_tx_open(tx) {
            let _ = engine.execute_in("BEGIN", tx); // an empty transaction cannot fail to open
        }
        tx
    }

    fn close(&mut self, engine: &mut Engine, session: u32) {
        if let Some(tx) = self.txs.remove(&session) {
            engine.set_current_session(session);
            rollback(engine, tx);
        }
        if self.sessions.remove(&session) {
            engine.set_current_session(session);
            engine.end_session(session);
        }
        engine.set_current_session(0);
    }

    /// Every session and transaction still open ends, as the crash ended
    /// them.
    pub(crate) fn finish(&mut self, engine: &mut Engine) {
        let open: Vec<u32> = self
            .sessions
            .iter()
            .copied()
            .chain(self.txs.keys().copied())
            .collect();
        for session in open {
            self.close(engine, session);
        }
    }
}

fn rollback(engine: &mut Engine, tx: TxId) {
    if engine.is_tx_open(tx) {
        let _ = engine.execute_in("ROLLBACK", tx); // an open transaction always rolls back
    }
}

/// The records that say whose the next SQL record is: `SESSION_OPEN`
/// first when `session` has not described itself in the current WAL file
/// (a new connection, or the first record after a checkpoint), then the
/// prefix. Read under the caller's engine write guard with `session`
/// current, so the image is that session's.
///
/// Nothing is marked here: the caller calls [`session_logged`] once the
/// bytes are in the log (a statement that fails writes nothing, and its
/// `SESSION_OPEN` must then come with the next one).
pub(crate) fn session_records(
    state: &crate::ServerState,
    session: u32,
    engine: &Engine,
    in_tx: bool,
) -> std::io::Result<Vec<u8>> {
    let described = state
        .wal_sessions_here
        .lock()
        .map_err(|_| std::io::Error::other("WAL session set poisoned"))?
        .contains(&session);
    let mut out = Vec::new();
    if !described {
        out.extend_from_slice(&encode_session_open(session, &engine.session_image())?);
    }
    out.extend_from_slice(&encode_session_prefix(session, in_tx)?);
    Ok(out)
}

/// The connection's records are in the log: its `SESSION_OPEN` now is
/// too. (A poisoned set is left unmarked: the session then describes
/// itself again, which recovery takes as a refresh.)
pub(crate) fn mark_logged(state: &crate::ServerState, conn: &crate::ConnState) {
    conn.wal_session_open
        .store(true, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut here) = state.wal_sessions_here.lock() {
        here.insert(conn.pid);
    }
}

/// A connection is going away: close its session in the log, which is
/// also what rolls back a transaction it left open (recovery ends the
/// session's transaction with the session). Called under the engine guard
/// that ends the session, so nothing another connection logs can land
/// between the session's last record and this.
///
/// A destructor has no one to return an error to. A failure here is said
/// on stderr; recovery then ends the session and rolls its transaction
/// back at the next `RUN_START` or at the end of the log.
pub(crate) fn log_session_end(state: &crate::ServerState, conn: &crate::ConnState) {
    if state.wal.is_none() {
        return;
    }
    conn.tx_logged
        .store(false, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut here) = state.wal_sessions_here.lock() {
        here.remove(&conn.pid);
    }
    if conn
        .wal_session_open
        .swap(false, std::sync::atomic::Ordering::Relaxed)
    {
        let logged = encode_session_close(conn.pid)
            .and_then(|r| crate::wal::append_wal_v3_group(state, &[r], false));
        if let Err(e) = logged {
            eprintln!(
                "spg-server: could not log the end of session {}: {e}",
                conn.pid
            );
        }
    }
}

/// v6.1.4 — the errors a subscriber goes on past: the object it is told
/// to create already exists there.
fn is_duplicate(e: &spg_engine::EngineError) -> bool {
    let msg = format!("{e:?}");
    [
        "DuplicateTable",
        "DuplicateIndex",
        "DuplicateUser",
        "AlreadyExists",
    ]
    .iter()
    .any(|k| msg.contains(k))
}
