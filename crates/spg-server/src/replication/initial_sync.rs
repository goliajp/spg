//! 9.2.0 — a subscription's tables and the copy of their rows.
//!
//! A subscription knows which tables it receives, each with the publisher
//! position its rows were copied at (`spg_engine::TableSync`). A refresh —
//! the one an enabled `CREATE SUBSCRIPTION` asks for, and each `REFRESH
//! PUBLICATION` — is done in the handshake of the worker's next stream.
//! The publisher, holding the engine alone so no transaction commits
//! meanwhile, lists the tables the publications cover now, reads the
//! committed rows of those new to the subscriber and the position its log
//! ends at: a transaction that committed up to there is in those rows, one
//! after it is not. The stream then resumes where the subscriber left off,
//! leaving out of each transaction that committed at or before the copy
//! what it did to the copied tables (`PublicationFilter::late_at`).
//! PostgreSQL's table synchronisation keeps the same promise with an
//! exported snapshot and a slot position.
//!
//! The subscriber applies the rows, takes the new table list and records
//! the refresh done under one engine lock, logged as one record
//! (`SUBSCRIPTION_SYNC`): after a crash either all of it is there or none,
//! and then the next stream copies the tables again from the start.
//!
//! The subscriber keeps its tables by the publisher's OID for them, in
//! decimal, which a rename or a move to another schema keeps.
//!
//! Handshake, after the subscriber's cluster id: `[u8 0]` for a
//! subscription made before 9.2.0 (it receives what the publications
//! cover), or `[u8 1][u32 n]` n × `[u16 len][oid][u64 copied at]` then
//! `[u8 refresh]` (0 none, 1 new tables join uncopied from the
//! subscription's position, 2 copied, 3 uncopied from now). After the
//! publisher's reply, for `[u8 1]`: `[u8 0]`, or `[u8 1][u64 position]`,
//! the new table list as above and `[u64 len][records]`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use spg_engine::subscriptions::TableSync;
use spg_storage::keyed_redo::{KeyedChange, TableChanges};

use super::PublicationFilter;
use crate::ServerState;

/// The publisher session the copied rows are applied in on the subscriber:
/// clear of the ids connections take (counting up from 1) and of the range
/// another server's sessions are mapped to (from `0x8000_0000`).
const COPY_SESSION: u32 = 0x7FFF_FFFF;

/// What the subscriber asks for in a refresh.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Refresh {
    /// New tables join uncopied, their changes received from the
    /// subscription's position (an enabled `copy_data = false` CREATE).
    FromStart,
    Copy,
    /// New tables join uncopied, their changes received from now on.
    FromNow,
}

/// The subscriber's tables and the refresh it asks for; `None` for a
/// subscription made before 9.2.0.
pub(super) type Ask = Option<(BTreeMap<String, u64>, Option<Refresh>)>;

fn put_tables(out: &mut Vec<u8>, tables: &BTreeMap<String, u64>) -> std::io::Result<()> {
    let n = u32::try_from(tables.len()).map_err(|_| std::io::Error::other("too many tables"))?;
    out.extend_from_slice(&n.to_le_bytes());
    for (key, at) in tables {
        let len =
            u16::try_from(key.len()).map_err(|_| std::io::Error::other("table name too long"))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(&at.to_le_bytes());
    }
    Ok(())
}

/// The handshake's table part for a subscription in state `sync`.
pub(super) fn put_ask(out: &mut Vec<u8>, sync: Option<&TableSync>) -> std::io::Result<()> {
    let Some((sync, tables)) = sync.and_then(|s| Some((s, s.tables.as_ref()?))) else {
        out.push(0);
        return Ok(());
    };
    out.push(1);
    put_tables(out, tables)?;
    out.push(match (sync.pending(), sync.copy, sync.done) {
        (false, ..) => 0,
        (true, true, _) => 2,
        (true, false, 0) => 1,
        (true, false, _) => 3,
    });
    Ok(())
}

fn u8_of(r: &mut impl Read) -> std::io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

fn u64_of(r: &mut impl Read) -> std::io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn tables_of(r: &mut impl Read) -> std::io::Result<BTreeMap<String, u64>> {
    let mut n = [0u8; 4];
    r.read_exact(&mut n)?;
    let mut tables = BTreeMap::new();
    for _ in 0..u32::from_le_bytes(n) {
        let mut len = [0u8; 2];
        r.read_exact(&mut len)?;
        let mut key = vec![0u8; usize::from(u16::from_le_bytes(len))];
        r.read_exact(&mut key)?;
        let key =
            String::from_utf8(key).map_err(|_| std::io::Error::other("table name not UTF-8"))?;
        tables.insert(key, u64_of(r)?);
    }
    Ok(tables)
}

/// Publisher: read the handshake's table part.
pub(super) fn read_ask(stream: &mut TcpStream) -> std::io::Result<Ask> {
    if u8_of(stream)? == 0 {
        return Ok(None);
    }
    let tables = tables_of(stream)?;
    let refresh = match u8_of(stream)? {
        0 => None,
        1 => Some(Refresh::FromStart),
        2 => Some(Refresh::Copy),
        3 => Some(Refresh::FromNow),
        other => return Err(std::io::Error::other(format!("unknown refresh {other}"))),
    };
    Ok(Some((tables, refresh)))
}

/// A refresh done on the publisher.
pub(super) struct Refreshed {
    /// Where the publisher's log ended when the rows were read.
    pub(super) at: u64,
    pub(super) tables: BTreeMap<String, u64>,
    /// The copied rows, as one transaction of [`COPY_SESSION`].
    pub(super) records: Vec<u8>,
}

/// Publisher: do the refresh asked for, if one is, send its outcome, and
/// narrow `filter` to the subscriber's tables (resuming at `resume`).
pub(super) fn answer(
    stream: &mut TcpStream,
    state: &ServerState,
    publications: &[String],
    ask: Ask,
    resume: u64,
    filter: &mut PublicationFilter,
) -> std::io::Result<()> {
    let Some((tables, refresh)) = ask else {
        return Ok(());
    };
    let Some(refresh) = refresh else {
        stream.write_all(&[0])?;
        filter.subscribe(&tables, resume);
        return Ok(());
    };
    let done = refresh_on_publisher(state, publications, &tables, refresh)?;
    let mut out = vec![1];
    out.extend_from_slice(&done.at.to_le_bytes());
    put_tables(&mut out, &done.tables)?;
    out.extend_from_slice(&(done.records.len() as u64).to_le_bytes());
    out.extend_from_slice(&done.records);
    stream.write_all(&out)?;
    filter.subscribe(&done.tables, resume);
    Ok(())
}

fn refresh_on_publisher(
    state: &ServerState,
    publications: &[String],
    had: &BTreeMap<String, u64>,
    refresh: Refresh,
) -> std::io::Result<Refreshed> {
    let mut eng =
        crate::handles::write(state).map_err(|_| std::io::Error::other("engine lock poisoned"))?;
    let at = super::current_wal_end(state)?;
    let mut tables = BTreeMap::new();
    let mut copied = Vec::new();
    let oids: std::collections::HashMap<_, _> = (eng.catalog_tables().into_iter())
        .map(|(key, oid, _)| (key, oid.to_string()))
        .collect();
    for key in eng.published_table_keys(publications) {
        let oid = oids[&key].clone();
        let joins_at = match (had.get(&oid), refresh) {
            (Some(&was), _) => was,
            (None, Refresh::FromStart) => 0,
            (None, Refresh::FromNow) => at,
            (None, Refresh::Copy) => {
                copied.push(key.clone());
                at
            }
        };
        tables.insert(oid, joins_at);
    }
    eng.set_current_session(0);
    let mut changes = Vec::new();
    for key in copied {
        let (schema, bare) = spg_sql::namespace::split_key(&key);
        let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let sql = format!("SELECT * FROM {}.{}", quote(schema), quote(bare));
        let spg_engine::QueryResult::Rows { columns, rows } = eng
            .execute(&sql)
            .map_err(|e| std::io::Error::other(format!("copying {key:?}: {e}")))?
        else {
            return Err(std::io::Error::other(format!("copying {key:?}: no rows")));
        };
        changes.push(TableChanges {
            table: key,
            columns: columns.into_iter().map(|c| c.name).collect(),
            key: Vec::new(),
            changes: rows
                .into_iter()
                .map(|r| KeyedChange::Insert { row: r.values })
                .collect(),
        });
    }
    drop(eng);
    let records = if changes.is_empty() {
        Vec::new()
    } else {
        use crate::wal_session::{encode_row_changes, encode_session_close, encode_session_prefix};
        let mut out = encode_session_prefix(COPY_SESSION, true)?;
        out.extend_from_slice(&crate::wal::encode_wal_record("BEGIN")?);
        out.extend_from_slice(&encode_row_changes(
            COPY_SESSION,
            &changes,
            Some(&state.metrics),
        )?);
        out.extend_from_slice(&encode_session_prefix(COPY_SESSION, true)?);
        out.extend_from_slice(&crate::wal::encode_wal_record("COMMIT")?);
        out.extend_from_slice(&encode_session_close(COPY_SESSION)?);
        out
    };
    Ok(Refreshed {
        at,
        tables,
        records,
    })
}

/// Subscriber: read the publisher's answer to a table part that was sent
/// (`Ok(None)` also for no refresh, or a stop asked for while reading).
pub(super) fn read_answer(
    stream: &mut TcpStream,
    shutdown: &Arc<AtomicBool>,
) -> std::io::Result<Option<Refreshed>> {
    let mut reader = Shutdownable { stream, shutdown };
    let read = (|| -> std::io::Result<Option<Refreshed>> {
        if u8_of(&mut reader)? == 0 {
            return Ok(None);
        }
        let at = u64_of(&mut reader)?;
        let tables = tables_of(&mut reader)?;
        let len = usize::try_from(u64_of(&mut reader)?)
            .map_err(|_| std::io::Error::other("copy too large"))?;
        let mut records = vec![0u8; len];
        reader.read_exact(&mut records)?;
        Ok(Some(Refreshed {
            at,
            tables,
            records,
        }))
    })();
    match read {
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(None),
        other => other,
    }
}

/// `read_exact_with_shutdown` as a reader: a stop asked for, or the peer
/// closing, ends the read with `Interrupted` / `UnexpectedEof`.
struct Shutdownable<'a> {
    stream: &'a mut TcpStream,
    shutdown: &'a Arc<AtomicBool>,
}

impl Read for Shutdownable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if super::read_exact_with_shutdown(self.stream, buf, self.shutdown)? {
            Ok(buf.len())
        } else if self.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            Err(std::io::ErrorKind::Interrupted.into())
        } else {
            Err(std::io::ErrorKind::UnexpectedEof.into())
        }
    }
}

/// Subscriber: apply the copied rows, take the new table list, record
/// refresh `done` and move the subscription's position to `resume`, where
/// the stream after the copy starts, under one lock and as one log record:
/// a crash right after it must not resume from a later position, which
/// would skip what committed in between. `Ok(false)` when the worker was
/// told to stop or the subscription was dropped.
pub(super) fn apply(
    state: &ServerState,
    name: &str,
    (done, resume): (u64, u64),
    refreshed: &Refreshed,
    replay: &mut crate::wal_session::ReplayState,
    log: &mut crate::wal_session::SubscriptionLog,
    shutdown: &Arc<AtomicBool>,
) -> std::io::Result<bool> {
    let mut eng =
        crate::handles::write(state).map_err(|_| std::io::Error::other("engine lock poisoned"))?;
    if shutdown.load(std::sync::atomic::Ordering::Acquire) || !eng.subscriptions().contains(name) {
        return Ok(false);
    }
    let logged = log.prepare(state, &mut eng, replay, &refreshed.records)?;
    if let Err(e) = crate::wal_session::apply_records(&refreshed.records, &mut eng, replay) {
        replay.finish(&mut eng);
        return Err(std::io::Error::other(format!(
            "subscription {name:?}: copying the published tables: {e}"
        )));
    }
    eng.subscription_synced(name, refreshed.tables.clone(), done);
    eng.subscription_advance(name, resume);
    if state.wal.is_some() {
        let record = crate::wal_session::encode_subscription_sync(
            name,
            (done, resume),
            &refreshed.tables,
            &logged,
        )?;
        crate::wal::write_wal_group(state, &[record])?;
        log.logged();
        exit_after_sync();
    }
    Ok(true)
}

/// `SPG_CHAOS_SUBSCRIPTION_EXIT_AFTER_SYNC=1`: end the process right after
/// a refresh is logged, with nothing flushed or unwound — a crash at that
/// point. Test-only.
fn exit_after_sync() {
    static EXIT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *EXIT.get_or_init(|| {
        std::env::var("SPG_CHAOS_SUBSCRIPTION_EXIT_AFTER_SYNC").is_ok_and(|v| v == "1")
    }) {
        eprintln!("spg-server: chaos — exiting after a subscription refresh");
        std::process::exit(86);
    }
}
