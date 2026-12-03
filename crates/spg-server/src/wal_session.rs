//! 9.2.0 — whose statement a WAL record is, and in which transaction.
//!
//! The WAL records SQL text, and recovery ran it on ONE session in file
//! order. That is the original execution only when there was one
//! connection. Measured on the published 9.1.0, each with a `kill -9` and a restart:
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
/// 9.2.0 — the table the next statement writes, by its catalog key
/// (`Engine::table_key`), written in front of a write while
/// `wal_level = logical`. The publisher decides from it whether the write
/// belongs to a publication; the spelling in the statement depends on the
/// session's search path, which the publisher's filter did not know
/// (`t` written under `search_path = a` was not `a.t` to it).
pub(crate) const WAL_V3_TYPE_TARGET: u8 = 0x0B;
/// 9.2.0 — what a subscription applied: `[u16 LE name length][name]
/// [u64 LE publisher LSN][the unit's records]`, written by the subscriber
/// under the lock it applied the unit under. Recovery applies the unit
/// the same way and moves the subscription to the LSN — one record, so
/// both happen or neither. A subscriber applied units to memory only:
/// a restart came back without every row it had received, and resumed past them.
pub(crate) const WAL_V3_TYPE_SUBSCRIPTION_UNIT: u8 = 0x0C;
/// 9.2.0 (S1) — rows a transaction wrote, addressed by key: a
/// `spg_storage::keyed_redo` payload, always behind a `SESSION` prefix
/// that puts it inside that session's transaction. A transaction the
/// server logs as its rows writes nothing until it commits, then
/// `BEGIN`, these, and `COMMIT` in one append; one that has to be logged
/// as statements after all writes its rows so far here first.
pub(crate) const WAL_V3_TYPE_ROW_CHANGES: u8 = 0x0D;

/// The largest payload one `ROW_CHANGES` record carries; a transaction's
/// rows past it go in more records (a v3 frame cannot hold 1 GiB).
const ROW_CHANGES_CHUNK_BYTES: usize = 16 << 20;

/// `ROW_CHANGES` records for `tables`, each behind a prefix that puts it
/// inside `session`'s transaction.
pub(crate) fn encode_row_changes(
    session: u32,
    tables: &[spg_storage::keyed_redo::TableChanges],
) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    // One record for the whole transaction when it fits, which is nearly
    // always; a large one goes table by table, halving what does not fit.
    let whole = spg_storage::keyed_redo::encode_keyed_changes(tables);
    if whole.len() <= ROW_CHANGES_CHUNK_BYTES {
        out.extend_from_slice(&encode_session_prefix(session, true)?);
        out.extend_from_slice(&encode_wal_v3_record(WAL_V3_TYPE_ROW_CHANGES, &whole)?);
        return Ok(out);
    }
    for t in tables {
        encode_table_changes(session, t, &mut out)?;
    }
    Ok(out)
}

/// 9.2.0 (S1/S2) — rows committed as one transaction of `session`:
/// `BEGIN`, the rows, `COMMIT`, to be appended at once. A crash that tears
/// them leaves an open transaction at the end of the log, which recovery rolls back.
pub(crate) fn encode_rows_as_transaction(
    state: &crate::ServerState,
    session: u32,
    engine: &Engine,
    tables: &[spg_storage::keyed_redo::TableChanges],
) -> std::io::Result<Vec<u8>> {
    let mut out = session_records(state, session, None, engine, true, "BEGIN")?;
    out.extend_from_slice(&crate::wal::encode_wal_record("BEGIN")?);
    out.extend_from_slice(&encode_row_changes(session, tables)?);
    out.extend_from_slice(&encode_session_prefix(session, true)?);
    out.extend_from_slice(&crate::wal::encode_wal_record("COMMIT")?);
    Ok(out)
}

fn encode_table_changes(
    session: u32,
    table: &spg_storage::keyed_redo::TableChanges,
    out: &mut Vec<u8>,
) -> std::io::Result<()> {
    let payload = spg_storage::keyed_redo::encode_keyed_changes(core::slice::from_ref(table));
    if payload.len() <= ROW_CHANGES_CHUNK_BYTES || table.changes.len() < 2 {
        out.extend_from_slice(&encode_session_prefix(session, true)?);
        out.extend_from_slice(&encode_wal_v3_record(WAL_V3_TYPE_ROW_CHANGES, &payload)?);
        return Ok(());
    }
    let (front, back) = table.changes.split_at(table.changes.len() / 2);
    for half in [front, back] {
        let part = spg_storage::keyed_redo::TableChanges {
            changes: half.to_vec(),
            ..table.clone()
        };
        encode_table_changes(session, &part, out)?;
    }
    Ok(())
}

pub(crate) fn encode_subscription_unit(
    name: &str,
    lsn: u64,
    unit: &[u8],
) -> std::io::Result<Vec<u8>> {
    let len = u16::try_from(name.len())
        .map_err(|_| std::io::Error::other("subscription name too long"))?;
    let mut payload = Vec::with_capacity(2 + name.len() + 8 + unit.len());
    payload.extend_from_slice(&len.to_le_bytes());
    payload.extend_from_slice(name.as_bytes());
    payload.extend_from_slice(&lsn.to_le_bytes());
    payload.extend_from_slice(unit);
    encode_wal_v3_record(WAL_V3_TYPE_SUBSCRIPTION_UNIT, &payload)
}

fn decode_subscription_unit(
    payload: &[u8],
    frame_off: usize,
) -> std::io::Result<(&str, u64, &[u8])> {
    let len = payload
        .get(..2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
        .ok_or_else(|| bad(frame_off, "subscription_unit"))?;
    let name = payload
        .get(2..2 + len)
        .and_then(|b| core::str::from_utf8(b).ok())
        .ok_or_else(|| bad(frame_off, "subscription_unit"))?;
    let lsn = payload
        .get(2 + len..10 + len)
        .map(|b| u64::from_le_bytes(b.try_into().expect("eight bytes")))
        .ok_or_else(|| bad(frame_off, "subscription_unit"))?;
    Ok((name, lsn, &payload[10 + len..]))
}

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

/// The prefix naming the session (and whether its transaction) the next SQL record ran in.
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
    /// A follower: refuse, since it would diverge from its primary from there on.
    Refuse,
    /// A subscriber: go on past a duplicate the subscriber already holds
    /// (a table or row it has of its own), refuse anything else (v6.1.4).
    TolerateDuplicates,
}

/// Recovery's view of the sessions and transactions the log describes.
/// A follower applying a primary's log keeps one for as long as it streams.
#[derive(Default)]
pub(crate) struct ReplayState {
    /// What a statement the engine rejects does to the stream.
    mode: ApplyMode,
    /// The log names another server's sessions (a follower's primary, a
    /// subscriber's publisher): each gets a session of its own here, from
    /// [`foreign_session`]. A follower's own clients number from the same
    /// counter, so the primary's session 1 would set, and end, the follower's.
    foreign: bool,
    /// The log's session ids and the sessions they got here.
    ///
    /// 9.2.0 — every subscription added the same fixed offset, so two
    /// publishers' sessions with the same id were one session on the
    /// subscriber: a unit from the second publisher replaced the first's
    /// search path, and the first's next write went to the second's schema.
    mapped: BTreeMap<u32, u32>,
    /// Each subscription's view of its publisher's sessions, for the
    /// `SUBSCRIPTION_UNIT` records this log holds.
    subscriptions: BTreeMap<String, ReplayState>,
    /// What the last volatile-inputs record carried, and its clock readings.
    pub(crate) volatiles: Option<spg_engine::StatementInputs>,
    pub(crate) wall: Vec<i64>,
    /// The COMMIT the next statement stops at (`WAL_V3_TYPE_COMMIT_LIMIT`).
    pub(crate) commit_limit: Option<(u32, Vec<u8>)>,
    /// What the last `SESSION` prefix said, waiting for its statement.
    prefix: Option<(u32, bool)>,
    /// The log was started by a release before 9.2.0, whose statements
    /// carry no `SESSION` prefix.
    pub(crate) older_release_log: bool,
    /// Each session's open transaction, in recovery's own slots.
    txs: BTreeMap<u32, TxId>,
    /// Sessions recovery has opened.
    sessions: BTreeSet<u32>,
    /// 9.2.0 (S1) — sessions whose transaction's rows could not be
    /// applied: recovery rolled the transaction back, and skips what the
    /// log holds of it until it ends, so no part of it commits.
    quarantined: BTreeSet<u32>,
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
            foreign: true,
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

    fn local(&mut self, session: u32) -> u32 {
        if !self.foreign {
            return session;
        }
        *self.mapped.entry(session).or_insert_with(foreign_session)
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
                let session = self.local(u32::from_le_bytes([*a, *b, *c, *d]));
                self.prefix = Some((session, *t != 0));
            }
            WAL_V3_TYPE_SESSION_CLOSE => {
                let id: [u8; 4] = payload
                    .try_into()
                    .map_err(|_| bad(frame_off, "session_close"))?;
                let id = u32::from_le_bytes(id);
                let session = self.local(id);
                self.close(engine, session);
                self.mapped.remove(&id);
            }
            WAL_V3_TYPE_RUN_START => {
                if !payload.is_empty() {
                    return Err(bad(frame_off, "run_start"));
                }
                self.finish(engine);
            }
            WAL_V3_TYPE_ROW_CHANGES => {
                let tables = spg_storage::keyed_redo::decode_keyed_changes(payload)
                    .map_err(|_| bad(frame_off, "row changes"))?;
                self.apply_rows(engine, &tables, frame_off)?;
            }
            WAL_V3_TYPE_SUBSCRIPTION_UNIT => {
                let (name, lsn, unit) = decode_subscription_unit(payload, frame_off)?;
                let mode = self.mode;
                let sub = self
                    .subscriptions
                    .entry(name.to_string())
                    .or_insert_with(|| ReplayState {
                        mode,
                        ..ReplayState::follower_boot()
                    });
                apply_records(unit, engine, sub)?;
                engine.subscription_advance(name, lsn);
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

    /// Apply a transaction's rows inside its session's transaction. Rows
    /// that do not apply mean the log and the data have parted: a follower
    /// refuses; recovery rolls the whole transaction back and says so,
    /// rather than committing the part that did.
    fn apply_rows(
        &mut self,
        engine: &mut Engine,
        tables: &[spg_storage::keyed_redo::TableChanges],
        frame_off: usize,
    ) -> std::io::Result<()> {
        let Some((session, true)) = self.prefix.take() else {
            return Err(bad(frame_off, "row changes outside a transaction"));
        };
        (self.volatiles, self.wall) = (None, Vec::new());
        if self.quarantined.contains(&session) {
            return Ok(());
        }
        // A subscriber's tables are its own: it runs the rows as
        // statements, under its own constraints, one at a time, and a
        // duplicate it already holds is passed over as for any statement.
        if self.mode == ApplyMode::TolerateDuplicates {
            engine.set_current_session(session);
            let statements = engine.row_change_statements(tables).map_err(|e| {
                std::io::Error::other(format!("apply rejected rows at offset {frame_off}: {e}"))
            })?;
            for sql in statements {
                self.prefix = Some((session, true));
                self.apply(engine, &sql, frame_off, false)?;
            }
            return Ok(());
        }
        engine.set_current_session(session);
        self.sessions.insert(session);
        let tx = self.transaction_for(engine, session, "");
        let Err(e) = engine.replay_row_changes(Some(tx), tables) else {
            return Ok(());
        };
        match self.mode {
            ApplyMode::Quarantine => {
                eprintln!(
                    "spg-server: WAL replay QUARANTINED a transaction's rows at offset \
                     {frame_off} (boot continues; the transaction is rolled back): {e:?}"
                );
                rollback(engine, tx);
                self.txs.remove(&session);
                self.quarantined.insert(session);
                Ok(())
            }
            ApplyMode::Refuse | ApplyMode::TolerateDuplicates => Err(std::io::Error::other(
                format!("apply rejected a transaction's rows at offset {frame_off}: {e}"),
            )),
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
        let older = self.older_release_log && self.prefix.is_none();
        let tx = match self.prefix.take() {
            None => {
                engine.set_current_session(0);
                engine.replay_as_older_release(older);
                None
            }
            Some((session, in_tx)) => {
                // 9.2.0 (S1) — the rest of a transaction whose rows were
                // quarantined, up to and including its end, is not applied.
                if in_tx && self.quarantined.contains(&session) {
                    if crate::wal_tx_edge(sql) != crate::TxEdge::Neither {
                        self.quarantined.remove(&session);
                    }
                    return Ok(spg_engine::QueryResult::CommandOk {
                        affected: 0,
                        modified_catalog: false,
                    });
                }
                engine.set_current_session(session);
                self.sessions.insert(session);
                in_tx.then(|| self.transaction_for(engine, session, sql))
            }
        };
        let dialect_was = engine.in_mysql_dialect();
        if mysql {
            engine.set_mysql_dialect(true);
        }
        spg_engine::replay_wall_readings(core::mem::take(&mut self.wall));
        engine.set_replay_commit_limit(self.commit_limit.take());
        // it committed where it first ran, perhaps under a build that
        // refused less
        let outcome = spg_engine::replaying_committed(|| match (tx, volatiles) {
            (Some(tx), Some(inputs)) => engine.replay_statement_in(tx, inputs, sql),
            (Some(tx), None) => engine.execute_in(sql, tx),
            (None, Some(inputs)) => engine.replay_statement(inputs, sql),
            (None, None) => engine.execute(sql),
        });
        if mysql && !dialect_was {
            engine.set_mysql_dialect(false);
        }
        if older {
            engine.replay_as_older_release(false);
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

    /// Every session and transaction still open ends, as the crash ended them.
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
        self.mapped.clear();
        for mut sub in core::mem::take(&mut self.subscriptions).into_values() {
            sub.finish(engine);
        }
    }

    /// The session here that the log's session `id` got, if it has one.
    pub(crate) fn mapped_session(&self, id: u32) -> Option<u32> {
        if self.foreign {
            self.mapped.get(&id).copied()
        } else {
            Some(id)
        }
    }
}

/// A session id for another server's session, from a range this server's
/// connections never reach (their ids count up from 1).
fn foreign_session() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    0x8000_0000 | (NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0x7FFF_FFFF)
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
/// current, so the image is that session's; `tx` is its transaction slot, if it has one.
///
/// Nothing is marked here: the caller calls [`session_logged`] once the
/// bytes are in the log (a statement that fails writes nothing, and its
/// `SESSION_OPEN` must then come with the next one).
pub(crate) fn session_records(
    state: &crate::ServerState,
    session: u32,
    tx: Option<TxId>,
    engine: &Engine,
    in_tx: bool,
    sql: &str,
) -> std::io::Result<Vec<u8>> {
    let described = state
        .wal_sessions_here
        .lock()
        .map_err(|_| std::io::Error::other("WAL session set poisoned"))?
        .contains(&session);
    let mut out = Vec::new();
    if !described {
        // Outside the connection's transaction: this record goes in front
        // of the transaction's first one, and a ROLLBACK after it has to
        // restore what it restores here.
        out.extend_from_slice(&encode_session_open(
            session,
            &engine.session_image_before(tx),
        )?);
    }
    out.extend_from_slice(&encode_session_prefix(session, in_tx)?);
    if state.wal_level.load(std::sync::atomic::Ordering::Acquire) == crate::WAL_LEVEL_LOGICAL
        && matches!(
            crate::replication::extract_owner_from_sql(sql),
            crate::replication::OwnerKind::Dml(_)
        )
        && let Some(key) = engine.write_target(sql)
    {
        out.extend_from_slice(&encode_wal_v3_record(WAL_V3_TYPE_TARGET, key.as_bytes())?);
    }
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

/// 9.2.0 — log a native-protocol statement that ran in the connection's
/// own slot: tagged with its session, and with its transaction when it
/// runs in one or ends one. A transaction whose COMMIT failed (so it ended
/// without its own record) is closed first. The native protocol writes its
/// `BEGIN` when it runs, not deferred.
pub(crate) fn log_native_statement(
    state: &crate::ServerState,
    engine: &Engine,
    conn: &crate::ConnState,
    sql: &str,
    sync_commit: bool,
) -> std::io::Result<()> {
    use std::sync::atomic::Ordering::Relaxed;
    // 9.2.0 — what ran, not what was asked for; see
    // `Engine::statement_ran_as_rollback`.
    let sql = if engine.statement_ran_as_rollback() {
        "ROLLBACK"
    } else {
        engine.statement_logged_as().unwrap_or(sql)
    };
    let edge = crate::wal_tx_edge(sql);
    let open_now = engine.is_tx_open(conn.tx_id);
    if conn.tx_logged.load(Relaxed) && !open_now && edge != crate::TxEdge::Closes {
        let records = session_records(state, conn.pid, Some(conn.tx_id), engine, true, "ROLLBACK")?;
        crate::wal::write_wal_statement(state, &records, "ROLLBACK", false)?;
        conn.tx_logged.store(false, Relaxed);
    }
    let in_tx = open_now || edge == crate::TxEdge::Closes;
    let records = session_records(state, conn.pid, Some(conn.tx_id), engine, in_tx, sql)?;
    let end = crate::wal::write_wal_statement(state, &records, sql, false)?;
    mark_logged(state, conn);
    conn.tx_logged.store(open_now, Relaxed);
    if open_now {
        Ok(()) // the COMMIT is the durability point
    } else if sync_commit {
        crate::wal::wal_flush_to(state, end)
    } else {
        state
            .async_commit_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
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
            .and_then(|r| crate::wal::write_wal_group(state, &[r]).map(|_| ()));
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

/// Apply complete WAL records, in the sessions and transactions they name.
pub(crate) fn apply_records(
    bytes: &[u8],
    eng: &mut spg_engine::Engine,
    replay: &mut crate::wal_session::ReplayState,
) -> std::io::Result<()> {
    let mut cur = 0usize;
    while let Some(rec) = crate::wal::next_record(&bytes[cur..])? {
        match rec.tag {
            Some(tag) => {
                crate::wal::dispatch_v3_record(tag, rec.payload, cur, eng, replay)?;
            }
            None => {
                let sql = core::str::from_utf8(rec.payload)
                    .map_err(|_| std::io::Error::other("non-UTF-8 SQL in a WAL record"))?;
                replay.apply(eng, sql, cur, false)?;
            }
        }
        cur += rec.len;
    }
    if cur != bytes.len() {
        return Err(std::io::Error::other(format!(
            "{} trailing byte(s) after the last whole WAL record",
            bytes.len() - cur
        )));
    }
    Ok(())
}

/// 9.2.0 — a subscription worker's account of which of its publisher's
/// sessions the current WAL file describes, so each unit it logs can be
/// recovered on its own: a unit names a session by id and carries the
/// session's description only the first time a stream uses it.
#[derive(Default)]
pub(crate) struct SubscriptionLog {
    described: BTreeSet<u32>,
    generation: u64,
    pending: BTreeSet<u32>,
}

impl SubscriptionLog {
    /// What to log for `unit`: a `SESSION_OPEN` for each session it uses
    /// that the current WAL file does not describe (the session as it
    /// stands here, before the unit), then the unit. Called before the
    /// unit is applied, under the same engine lock.
    pub(crate) fn prepare(
        &mut self,
        state: &crate::ServerState,
        engine: &mut Engine,
        replay: &ReplayState,
        unit: &[u8],
    ) -> std::io::Result<Vec<u8>> {
        let generation = state
            .wal_generation
            .load(std::sync::atomic::Ordering::Acquire);
        if generation != self.generation {
            self.described.clear();
            self.generation = generation;
        }
        let id_of = |p: &[u8]| -> std::io::Result<u32> {
            p.get(..4)
                .map(|b| u32::from_le_bytes(b.try_into().expect("four bytes")))
                .ok_or_else(|| std::io::Error::other("short session record"))
        };
        let mut out = Vec::new();
        self.pending.clear();
        let mut cur = 0usize;
        while let Some(rec) = crate::wal::next_record(&unit[cur..])? {
            match rec.tag {
                Some(WAL_V3_TYPE_SESSION_OPEN) => {
                    self.pending.insert(id_of(rec.payload)?);
                }
                Some(WAL_V3_TYPE_SESSION) => {
                    let id = id_of(rec.payload)?;
                    if !self.described.contains(&id)
                        && self.pending.insert(id)
                        && let Some(local) = replay.mapped_session(id)
                    {
                        let image = engine.session_image_outside(local, None);
                        out.extend_from_slice(&encode_session_open(id, &image)?);
                    }
                }
                _ => {}
            }
            cur += rec.len;
        }
        out.extend_from_slice(unit);
        Ok(out)
    }

    /// The prepared records are in the log.
    pub(crate) fn logged(&mut self) {
        self.described.append(&mut self.pending);
    }
}

/// 9.2.0 — what a copy of the log that starts at the WAL's current end
/// needs in front of it, besides a snapshot, to recover what the server
/// holds: the transactions still open (their records so far, which the
/// snapshot of committed data does not have) and the sessions they run
/// in. A follower bootstrapping from a snapshot and a full backup are
/// such copies; before 9.2.0 a transaction open at that moment reached
/// them without its first half (measured: a follower held `2 99` where
/// its primary held `1 2 99`), and a session's `SET search_path` before
/// it did not reach them at all (`public99` where the primary wrote
/// `s199`).
///
/// A session with no transaction open describes itself again in front of
/// its next record instead: it is taken out of `wal_sessions_here`, so
/// the copy sees its image as it stands then. A session with one open
/// gets its image as it stood before the transaction changed any setting,
/// then the transaction's records from its `BEGIN` on.
///
/// Called with the engine write lock held, so nothing is written to the
/// log while this reads it.
pub(crate) fn handoff_preamble(
    state: &crate::ServerState,
    engine: &mut Engine,
) -> std::io::Result<Vec<u8>> {
    let (Some(wal), Some(path)) = (state.wal.as_ref(), state.wal_path.as_ref()) else {
        return Ok(Vec::new());
    };
    let log = {
        let w = wal
            .lock()
            .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
        // The records end here; the file runs on in zeros.
        let end = w.end_offset();
        let mut bytes = std::fs::read(path)?;
        bytes.truncate(usize::try_from(end).unwrap_or(usize::MAX));
        bytes
    };
    let mut open = open_transactions(&log)?;
    let conns: Vec<(u32, TxId)> = state
        .connections
        .read()
        .map_err(|_| std::io::Error::other("connection list poisoned"))?
        .iter()
        .map(|c| (c.pid, c.tx_id))
        .collect();
    let mut here = state
        .wal_sessions_here
        .lock()
        .map_err(|_| std::io::Error::other("WAL session set poisoned"))?;
    let mut out = Vec::new();
    for (pid, tx) in conns {
        match open.remove(&pid) {
            Some(records) => {
                // 9.2.0 — the session lives in its connection's handle;
                // what that handle last published is its image.
                let _ = tx;
                let image = engine.published_session_image(pid).ok_or_else(|| {
                    std::io::Error::other(format!(
                        "session {pid} has an open transaction but no published settings"
                    ))
                })?;
                out.extend_from_slice(&encode_session_open(pid, &image)?);
                out.extend_from_slice(&records);
            }
            None => {
                here.remove(&pid);
            }
        }
    }
    // A session the log leaves in a transaction but that is no longer
    // connected ended without its SESSION_CLOSE reaching the log; the
    // copy rolls it back like recovery would, by never seeing it.
    Ok(out)
}

/// Each session's open transaction in `log`: the records from its
/// `BEGIN` on, with the session and volatile-input records in front of
/// each statement.
fn open_transactions(log: &[u8]) -> std::io::Result<BTreeMap<u32, Vec<u8>>> {
    let mut txs: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let mut prefix: Vec<u8> = Vec::new();
    let mut session: Option<(u32, bool)> = None;
    let mut cur = 0usize;
    while let Some(rec) = crate::wal::next_record(&log[cur..])? {
        let raw = &log[cur..cur + rec.len];
        cur += rec.len;
        let statement = match rec.tag {
            None => Some(
                core::str::from_utf8(rec.payload)
                    .map_err(|_| std::io::Error::other("non-UTF-8 SQL in WAL record"))?
                    .to_string(),
            ),
            Some(tag) => crate::wal::statement_of_record(tag, rec.payload, cur)?.map(|(s, _)| s),
        };
        let Some(sql) = statement else {
            let id = || -> std::io::Result<u32> {
                let b = rec
                    .payload
                    .get(..4)
                    .ok_or_else(|| std::io::Error::other("short session record"))?;
                Ok(u32::from_le_bytes(b.try_into().expect("four bytes")))
            };
            match rec.tag {
                Some(WAL_V3_TYPE_SESSION) => {
                    session = Some((id()?, rec.payload.get(4).is_some_and(|b| *b != 0)));
                    prefix.extend_from_slice(raw);
                }
                Some(
                    crate::wal::WAL_V3_TYPE_VOLATILE_INPUTS
                    | crate::wal::WAL_V3_TYPE_COMMIT_LIMIT
                    | WAL_V3_TYPE_TARGET,
                ) => {
                    prefix.extend_from_slice(raw);
                }
                Some(WAL_V3_TYPE_SESSION_OPEN | WAL_V3_TYPE_SESSION_CLOSE) => {
                    txs.remove(&id()?);
                }
                Some(WAL_V3_TYPE_RUN_START) => txs.clear(),
                // 9.2.0 (S1) — rows of an open transaction are part of it.
                Some(WAL_V3_TYPE_ROW_CHANGES) => {
                    let mut unit = core::mem::take(&mut prefix);
                    unit.extend_from_slice(raw);
                    if let Some((s, true)) = session.take()
                        && let Some(t) = txs.get_mut(&s)
                    {
                        t.extend_from_slice(&unit);
                    }
                }
                _ => {}
            }
            continue;
        };
        let mut unit = core::mem::take(&mut prefix);
        unit.extend_from_slice(raw);
        let Some((s, true)) = session.take() else {
            continue;
        };
        match crate::wal_tx_edge(&sql) {
            crate::TxEdge::Opens => {
                txs.insert(s, unit);
            }
            crate::TxEdge::Closes => {
                txs.remove(&s);
            }
            _ => {
                if let Some(t) = txs.get_mut(&s) {
                    t.extend_from_slice(&unit);
                }
            }
        }
    }
    Ok(txs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SESSION_OPEN` for session `id` with `search_path` set to `path`.
    fn open_record(engine: &mut Engine, id: u32, path: &str) -> Vec<u8> {
        engine.set_current_session(id);
        engine
            .execute(&format!("SET search_path = {path}"))
            .expect("set");
        let image = engine.session_image();
        engine.set_current_session(0);
        encode_session_open(id, &image).expect("encode")
    }

    fn feed(state: &mut ReplayState, engine: &mut Engine, bytes: &[u8]) {
        let mut cur = 0;
        while let Some(rec) = crate::wal::next_record(&bytes[cur..]).expect("record") {
            match rec.tag {
                Some(tag) => {
                    crate::wal::dispatch_v3_record(tag, rec.payload, cur, engine, state)
                        .expect("dispatch");
                }
                None => {
                    let sql = core::str::from_utf8(rec.payload).expect("utf8");
                    state.apply(engine, sql, cur, false).expect("apply");
                }
            }
            cur += rec.len;
        }
    }

    fn count(engine: &mut Engine, table: &str) -> String {
        match engine
            .execute(&format!("SELECT count(*) FROM {table}"))
            .expect("count")
        {
            spg_engine::QueryResult::Rows { rows, .. } => format!("{:?}", rows[0].values[0]),
            other => panic!("{other:?}"),
        }
    }

    /// Two subscriptions whose publishers name a session by the same id —
    /// every server that runs as PID 1 in its container numbers its
    /// connections alike — keep two sessions on the subscriber. Both were
    /// mapped by the same fixed offset to ONE session: the second
    /// publisher's search path replaced the first's, and the first's next
    /// write went to the second's schema.
    #[test]
    fn two_publishers_sessions_with_one_id_stay_apart() {
        let mut engine = Engine::new();
        for sql in [
            "CREATE SCHEMA a",
            "CREATE SCHEMA b",
            "CREATE TABLE a.t (id INT)",
            "CREATE TABLE b.t (id INT)",
        ] {
            engine.execute(sql).expect("ddl");
        }
        let open_a = open_record(&mut engine, 2, "a");
        let open_b = open_record(&mut engine, 2, "b");
        let mut insert = encode_session_prefix(2, false).expect("prefix");
        insert.extend_from_slice(
            &crate::wal::encode_wal_record("INSERT INTO t VALUES (1)").expect("sql"),
        );
        let (mut sub1, mut sub2) = (ReplayState::for_subscriber(), ReplayState::for_subscriber());
        feed(&mut sub1, &mut engine, &open_a);
        feed(&mut sub1, &mut engine, &insert);
        feed(&mut sub2, &mut engine, &open_b);
        feed(&mut sub2, &mut engine, &insert);
        feed(&mut sub1, &mut engine, &insert);
        assert_eq!(count(&mut engine, "a.t"), "BigInt(2)");
        assert_eq!(count(&mut engine, "b.t"), "BigInt(1)");
    }
}
