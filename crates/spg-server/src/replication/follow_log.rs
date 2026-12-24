//! How a follower takes its primary's log: into its own log, then into its
//! engine, and in step with each other at any stop.
//!
//! What is appended is whole statements, each with the records in front of
//! it that say how it ran. So the log never ends inside one, once recovery
//! has cut what a torn write left, and where it ends is where the stream goes
//! on ([`WalFile::followed_pos`]).

use std::collections::BTreeMap;
use std::io::Read;
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::follower_exit::{Place, reached};
use super::position;
use crate::ServerState;
use crate::wal_file::WalFile;
use crate::wal_session::ReplayState;

/// Held while a follower's log holds records its engine has not applied.
/// Outside it the two agree, which is what a checkpoint pairs. Taken in
/// front of the engine lock and the WAL locks, never while one is held. In
/// it are the primary's sessions, and the ids they have here.
static FOLLOW_SECTION: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

pub(crate) fn section() -> MutexGuard<'static, BTreeMap<u32, u32>> {
    FOLLOW_SECTION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn lock(wal: &Mutex<WalFile>) -> std::io::Result<MutexGuard<'_, WalFile>> {
    wal.lock()
        .map_err(|_| std::io::Error::other("wal mutex poisoned"))
}

/// The primary's position the next handshake asks for; `None` when nothing
/// beside the log says it.
pub(super) fn asked_position(wal: &WalFile, wal_path: &Path) -> Option<u64> {
    wal.followed_pos()
        .or_else(|| position::read_applied(wal_path))
}

/// Where the stream starts: 0 asks for a copy of the database.
pub(super) fn start_offset(
    wal: &Mutex<WalFile>,
    db_path: &Path,
    wal_path: &Path,
) -> std::io::Result<u64> {
    if !db_path.exists() {
        return Ok(0);
    }
    if let Some(pos) = asked_position(&*lock(wal)?, wal_path) {
        return Ok(pos);
    }
    // the files say nothing, but the database and its log are here: right
    // only when the primary's log was empty at the first handshake
    let n = std::fs::metadata(wal_path).map_or(0, |m| m.len());
    if n > 0 {
        eprintln!(
            "spg-server: follower sidecar .applied_pos missing — \
             falling back to wal length {n}; this is byte-exact \
             only if master's wal_position was 0 at first handshake"
        );
    }
    Ok(n)
}

/// The records behind `applied` are not applied, those in front of it are.
pub(super) fn note_applied(state: &ServerState, wal_path: &Path, applied: u64) {
    state
        .lag_state
        .follower_applied_pos
        .store(applied, Ordering::Release);
    if let Err(e) = position::write_applied(wal_path, applied) {
        eprintln!("spg-server: follower sidecar write failed at offset {applied}: {e}");
    }
}

/// The primary has no copy to send: its log goes on behind `applied`.
pub(super) fn go_on(
    state: &ServerState,
    wal: &Mutex<WalFile>,
    wal_path: &Path,
    applied: u64,
) -> std::io::Result<()> {
    let _section = section();
    state
        .lag_state
        .follower_applied_pos
        .store(applied, Ordering::Release);
    place_asked(&*lock(wal)?, wal_path, applied)
}

/// Write the position asked with where nothing says one. What is there
/// stays: a checkpoint begun since the question says 0 until it is done.
fn place_asked(wal: &WalFile, wal_path: &Path, applied: u64) -> std::io::Result<()> {
    if applied > 0 && asked_position(wal, wal_path).is_some() {
        return Ok(());
    }
    position::write_applied(wal_path, applied)
}

/// The primary's database, sent when it has no log from the position asked.
pub(super) struct Copy {
    snapshot: Vec<u8>,
    /// The position in the primary's log it pairs with.
    pub(super) pos: u64,
    /// The records the log behind `pos` needs in front of it: the primary's
    /// open transactions so far and their sessions.
    preamble: Vec<u8>,
}

fn read_u64(stream: &mut TcpStream) -> std::io::Result<u64> {
    let mut buf = [0u8; 8];
    stream.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

fn read_bytes(stream: &mut TcpStream, len: u64) -> std::io::Result<Vec<u8>> {
    let len = usize::try_from(len)
        .map_err(|_| std::io::Error::other("a copy's length exceeds usize range"))?;
    let mut bytes = vec![0u8; len];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl Copy {
    pub(super) fn receive(stream: &mut TcpStream, snapshot_len: u64) -> std::io::Result<Self> {
        let snapshot = read_bytes(stream, snapshot_len)?;
        let pos = read_u64(stream)?;
        let len = read_u64(stream)?;
        let preamble = read_bytes(stream, len)?;
        Ok(Self {
            snapshot,
            pos,
            preamble,
        })
    }

    /// Make the files and the engine this copy. `asked` is the position the
    /// handshake asked with, and what a start asks again after a stop in
    /// here: the primary then sends a copy again.
    pub(super) fn install(
        &self,
        state: &ServerState,
        wal: &Mutex<WalFile>,
        (db_path, wal_path): (&Path, &Path),
        asked: u64,
        replay: &mut ReplayState,
    ) -> std::io::Result<()> {
        let mut section = section();
        lock(wal)?.place_followed(asked)?;
        crate::write_atomic(db_path, &self.snapshot)?;
        reached(Place::Snapshot)?;
        // the preamble starts this server's own log, so its recovery
        // replays it too
        lock(wal)?.reset_to(&self.preamble)?;
        reached(Place::Reset)?;
        {
            // into the engine the server set up, not a new one
            let mut engine = crate::handles::write(state)
                .map_err(|_| std::io::Error::other("engine lock poisoned"))?;
            engine.install_snapshot(&self.snapshot).map_err(|e| {
                std::io::Error::other(format!("follower restore from snapshot: {e}"))
            })?;
            // the copy replaces the data, and with it every transaction the
            // engine had open
            *replay = ReplayState::for_follower();
            super::refused_record::forget();
            crate::wal_session::apply_records(&self.preamble, &mut engine, replay)?;
        }
        section.clone_from(replay.mapped());
        reached(Place::Installed)?;
        // the log is the primary's from here on, its open transactions too:
        // a start alone that ends those must be able to tell
        lock(wal)?.append_followed(&[], self.pos)?;
        note_applied(state, wal_path, self.pos);
        Ok(())
    }
}

/// Whether a record only says how the statement or the rows behind it ran.
pub(crate) fn is_statement_prefix(tag: Option<u8>) -> bool {
    use crate::wal::{
        WAL_V3_TYPE_COMMIT_LIMIT, WAL_V3_TYPE_SESSION_READS, WAL_V3_TYPE_VOLATILE_INPUTS,
    };
    use crate::wal_session::{WAL_V3_TYPE_SESSION, WAL_V3_TYPE_TARGET};
    matches!(
        tag,
        Some(
            WAL_V3_TYPE_SESSION
                | WAL_V3_TYPE_TARGET
                | WAL_V3_TYPE_COMMIT_LIMIT
                | WAL_V3_TYPE_SESSION_READS
                | WAL_V3_TYPE_VOLATILE_INPUTS
        )
    )
}

/// How many bytes at the front of `bytes` are whole statements, and what is
/// wrong with the record behind them, if anything. A record that belongs to
/// the statement behind it counts with that one.
fn whole_statements(bytes: &[u8]) -> (usize, Option<std::io::Error>) {
    let (mut end, mut cur) = (0, 0);
    loop {
        match crate::wal::next_record(&bytes[cur..]) {
            Ok(Some(rec)) => {
                cur += rec.len;
                if !is_statement_prefix(rec.tag) {
                    end = cur;
                }
            }
            Ok(None) => return (end, None),
            Err(e) => return (end, Some(e)),
        }
    }
}

/// Log and apply what `payload` completes. `applied` moves with every
/// statement applied; what is not whole yet stays in `pending`.
pub(super) fn take_frame(
    state: &ServerState,
    wal: &Mutex<WalFile>,
    wal_path: &Path,
    payload: &[u8],
    pending: &mut Vec<u8>,
    applied: &mut u64,
    replay: &mut ReplayState,
) -> std::io::Result<()> {
    reached(Place::Frame)?;
    let mut section = section();
    let from = *applied;
    if from > 0 && asked_position(&*lock(wal)?, wal_path) == Some(0) {
        return Err(std::io::Error::other(
            "a CHECKPOINT failed inside its new log; the primary is asked for a copy",
        ));
    }
    pending.extend_from_slice(payload);
    let (whole, damage) = whole_statements(pending);
    let refused = super::refused_record::within(from, whole);
    let len = refused.as_ref().map_or(whole, |(len, _)| *len);
    if len > 0 {
        let (offset, logged) = {
            let mut w = lock(wal)?;
            let offset = w.end_offset();
            let logged = w
                .append_followed(&pending[..len], from)
                .and_then(|_| reached(Place::Synced))
                .and_then(|()| w.file().sync_data());
            (offset, logged)
        };
        let done = logged
            .and_then(|()| reached(Place::Logged))
            .and_then(|()| apply(state, &pending[..len], applied, replay))
            .and_then(|()| reached(Place::Applied));
        section.clone_from(replay.mapped());
        if let Err(e) = done {
            cut_to_applied(state, wal, wal_path, offset + (*applied - from), *applied);
            replay.forget_prefix();
            return Err(e);
        }
        pending.drain(..len);
        note_applied(state, wal_path, *applied);
    }
    if let Some((_, e)) = refused {
        let mut engine = crate::handles::write(state)
            .map_err(|_| std::io::Error::other("engine lock poisoned"))?;
        replay.let_readers_in(&mut engine);
        return Err(e);
    }
    match damage {
        Some(e) => Err(std::io::Error::other(format!(
            "replicated WAL behind follower offset {applied}: {e}"
        ))),
        None => Ok(()),
    }
}

/// Apply whole statements, as recovery does: with the sessions and
/// transactions the records name.
fn apply(
    state: &ServerState,
    bytes: &[u8],
    applied: &mut u64,
    replay: &mut ReplayState,
) -> std::io::Result<()> {
    let from = *applied;
    let (mut cur, mut in_transaction) = (0usize, false);
    while let Some(rec) = crate::wal::next_record(&bytes[cur..])? {
        if rec.tag == Some(crate::wal_session::WAL_V3_TYPE_SESSION) {
            in_transaction = rec.payload.last().is_some_and(|t| *t != 0);
        }
        let at = usize::try_from(from + cur as u64).unwrap_or(usize::MAX);
        {
            let mut engine = crate::handles::write(state)
                .map_err(|_| std::io::Error::other("engine lock poisoned"))?;
            let done = if let Some(tag) = rec.tag {
                crate::wal::dispatch_v3_record(tag, rec.payload, at, &mut engine, replay).map(drop)
            } else {
                core::str::from_utf8(rec.payload)
                    .map_err(|_| std::io::Error::other("non-UTF-8 SQL in replicated WAL record"))
                    .and_then(|sql| replay.apply(&mut engine, sql, at, false))
            };
            if let Err(e) = done {
                if super::refused_record::passes(&e, in_transaction) {
                    return Err(e);
                }
                let open = in_transaction || replay.in_transaction(&engine);
                return Err(super::refused_record::refused(*applied, open, &e));
            }
        }
        cur += rec.len;
        if !is_statement_prefix(rec.tag) {
            *applied = from + cur as u64;
            in_transaction = false;
        }
        reached(Place::Record)?;
    }
    Ok(())
}

/// Take what is not applied out of the log again, and with it out of the
/// position. Nobody may see the two apart, so this does not return before
/// it is done: the caller holds the section.
fn cut_to_applied(
    state: &ServerState,
    wal: &Mutex<WalFile>,
    wal_path: &Path,
    offset: u64,
    applied: u64,
) {
    let cut = || {
        let mut w = wal.lock().unwrap_or_else(PoisonError::into_inner);
        w.cut(offset)?;
        w.file().sync_data()?;
        w.place_followed(applied)
    };
    while let Err(e) = cut() {
        eprintln!(
            "spg-server: follower: cutting {} back to offset {offset} failed: {e} — retrying",
            wal_path.display()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    state
        .lag_state
        .follower_applied_pos
        .store(applied, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client's append between the follower's and the cut ends the pair
    /// behind what is applied.
    #[test]
    fn a_cut_places_the_follower_where_it_has_applied() {
        let wal_path = crate::wal_file::followed::tests::empty_log("cut");
        let mut w = WalFile::open_append(&wal_path).unwrap();
        w.append(b"preamble").unwrap();
        let offset = w.append_followed(b"onetwo", 100).unwrap();
        w.append(b"a client's").unwrap();
        w.cut(offset + 3).unwrap();
        w.place_followed(103).unwrap();
        assert_eq!(asked_position(&w, &wal_path), Some(103));
        assert_eq!(w.followed_pos(), None);
        // and a cut with the pair still there
        let offset = w.append_followed(b"twothree", 103).unwrap();
        w.cut(offset + 3).unwrap();
        w.place_followed(106).unwrap();
        assert_eq!(asked_position(&w, &wal_path), Some(106));
        assert_eq!(position::read_applied(&wal_path), Some(106));
    }

    /// A checkpoint that began while the follower waited for its primary's
    /// answer still asks for a copy, should it be cut short.
    #[test]
    fn the_answer_leaves_a_position_a_checkpoint_has_placed() {
        let wal_path = crate::wal_file::followed::tests::empty_log("answer");
        let mut w = WalFile::open_append(&wal_path).unwrap();
        w.append_followed(b"one", 100).unwrap();
        assert_eq!(asked_position(&w, &wal_path), Some(103));
        w.place_followed(0).unwrap();
        place_asked(&w, &wal_path, 103).unwrap();
        assert_eq!(asked_position(&w, &wal_path), Some(0));
        // nothing says one, or the primary was empty
        let mut said = wal_path.clone().into_os_string();
        said.push(".applied_pos");
        std::fs::remove_file(said).unwrap();
        place_asked(&w, &wal_path, 8).unwrap();
        assert_eq!(position::read_applied(&wal_path), Some(8));
        place_asked(&w, &wal_path, 0).unwrap();
        assert_eq!(position::read_applied(&wal_path), Some(0));
    }

    /// A torn write ended the log between a statement and the records in
    /// front of it. Nothing of those is left for what comes next.
    #[test]
    fn a_log_that_ends_in_a_prefix_is_read_up_to_the_statement_in_front() {
        use crate::wal::{encode_wal_record, encode_wal_volatile_inputs, replay_wal_bytes_with};
        use crate::wal_session::{apply_records, encode_session_prefix};
        let prefix = encode_session_prefix(7, true).unwrap();
        let inputs = spg_engine::StatementInputs::decode(&[0; 24]).unwrap().0;
        let inputs = encode_wal_volatile_inputs(Some(inputs), &[1]).unwrap();
        let create = encode_wal_record("CREATE TABLE a (i int)").unwrap();
        let mut engine = spg_engine::Engine::new();
        let mut state = ReplayState::follower_boot();
        let mut read = |bytes: &[u8], state: &mut ReplayState| {
            replay_wal_bytes_with(bytes, &mut engine, state)
                .unwrap()
                .valid_bytes
        };
        let bytes = [&create[..], &prefix, &inputs].concat();
        assert_eq!(read(&bytes, &mut state), create.len());
        assert!(state.between_statements());
        assert_eq!(read(&prefix, &mut ReplayState::follower_boot()), 0);
        let insert = encode_wal_record("INSERT INTO a VALUES (1)").unwrap();
        apply_records(&insert, &mut engine, &mut state).unwrap();
        let there = engine.execute("SELECT i FROM a").unwrap();
        let spg_engine::QueryResult::Rows { rows, .. } = there else {
            panic!("{there:?}");
        };
        assert_eq!(rows.len(), 1, "it went into a transaction of session 7");
    }
}
