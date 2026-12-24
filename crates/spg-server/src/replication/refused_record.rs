//! A record of the primary's that this follower cannot apply: replication
//! stays in front of it, over any number of starts. Passing it over would
//! part the two databases without a word.
//!
//! The stream takes such a record out of the log again, and once it has said
//! so, does not log it a second time: a start without `SPG_FOLLOW_OF`, which
//! is a way on, would quarantine it and apply what is behind it. A follower
//! killed before it said so finds the record in its log at its next start,
//! which cuts the log in front of it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use spg_engine::{Engine, EngineError};

use super::follow_log::is_statement_prefix;
use crate::TxEdge;
use crate::wal::{WalReplay, next_record, statement_of_record};
use crate::wal_session::{ReplayState, WAL_V3_TYPE_SESSION};

/// The primary's position of the record refused last, and what was said.
/// Clients write nothing here, so it is refused again until the next start
/// or copy.
static REFUSED: Mutex<Option<(u64, String)>> = Mutex::new(None);

fn last() -> MutexGuard<'static, Option<(u64, String)>> {
    REFUSED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A copy of the primary replaces the data the record was refused by.
pub(super) fn forget() {
    *last() = None;
}

/// How many of the `len` bytes the primary's log has from `from` on are in
/// front of the refused record, when it is among them, and its error.
pub(super) fn within(from: u64, len: usize) -> Option<(usize, std::io::Error)> {
    let refused = last();
    let (at, said) = refused.as_ref()?;
    let in_front = usize::try_from(at.checked_sub(from)?).ok()?;
    (in_front < len).then(|| (in_front, std::io::Error::other(said.clone())))
}

/// Remember the record at `position` of the primary's log as refused; the
/// error says what an operator can do about it. Removing what the record
/// collides with is a way on only while the primary has no transaction open
/// there, the record's own or another: the start that removes it ends them,
/// and their first halves do not come again.
pub(super) fn refused(
    position: u64,
    open_transaction: bool,
    why: &dyn std::fmt::Display,
) -> std::io::Error {
    let remove = if open_transaction {
        ""
    } else {
        "start this server once without SPG_FOLLOW_OF, remove the object the record collides \
         with, and start it with SPG_FOLLOW_OF again; or "
    };
    let said = format!(
        "the primary's record at position {position} cannot be applied: {why}. This follower \
         answers queries and stays at what the primary had in front of it. To go on, {remove}\
         make a new base copy: stop this server, move its database file and its WAL file away \
         and start it again"
    );
    *last() = Some((position, said.clone()));
    std::io::Error::other(said)
}

/// The error of a statement the engine rejected. A lock a client holds, a
/// client in the database to drop and a full disk end by themselves, and
/// leave the statement as if it had not run: the kind says so.
pub(crate) fn rejected(what: &str, e: &EngineError) -> std::io::Error {
    use std::io::ErrorKind;
    let kind = match e {
        EngineError::LockWouldBlock | EngineError::DeferrableWouldBlock => ErrorKind::WouldBlock,
        EngineError::Unsupported(m) if m.contains("\" is being accessed by other users") => {
            ErrorKind::ResourceBusy
        }
        // what a sort could not write to or read from its temporary file
        EngineError::Internal(m) if m.starts_with("temp run ") && m.contains(": Io(") => {
            ErrorKind::StorageFull
        }
        _ => ErrorKind::Other,
    };
    let say = if kind == ErrorKind::StorageFull {
        "; a start of this server tries again"
    } else {
        ""
    };
    std::io::Error::new(kind, format!("{what}: {e}{say}"))
}

/// Whether the same record may apply at the next try. Any error but a wait
/// ends the transaction it is met in, which only a start brings back.
pub(super) fn passes(e: &std::io::Error, in_transaction: bool) -> bool {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::WouldBlock => true,
        ErrorKind::ResourceBusy | ErrorKind::StorageFull => !in_transaction,
        _ => false,
    }
}

/// Why a follower's recovery ends early.
#[derive(Debug)]
pub(crate) enum Stop {
    /// It would quarantine the record `at` bytes into the file, in the part
    /// of the log that is the primary's.
    At { at: usize, why: String },
    /// The log was cut in front of that record: the start begins again, on
    /// a log it can apply.
    StartOver,
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::At { at, why } => write!(f, "the followed log's record at offset {at}: {why}"),
            Self::StartOver => f.write_str("the followed log was cut"),
        }
    }
}

impl std::error::Error for Stop {}

fn stop_of(e: &std::io::Error) -> Option<&Stop> {
    e.get_ref().and_then(|e| e.downcast_ref())
}

/// Run `start` until it does not ask to begin again. Each time it does, the
/// log is shorter.
pub(crate) fn over_again(mut start: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    loop {
        match start() {
            Err(e) if matches!(stop_of(&e), Some(Stop::StartOver)) => {}
            ended => return ended,
        }
    }
}

/// Replay a follower's log at `path`, of which `bytes` start at
/// `state.origin`.
pub(crate) fn recover(
    path: &Path,
    bytes: &[u8],
    engine: &mut Engine,
    state: &mut ReplayState,
) -> std::io::Result<WalReplay> {
    let range = crate::wal_file::followed::followed_range(path)?;
    state.origin.followed_from = range.map(|(_, from)| from);
    let e = match crate::wal::replay_wal_bytes_with(bytes, engine, state) {
        Ok(replay) => {
            let base = state.origin.base;
            super::follow_sessions::after_skip(path, base, base + replay.valid_bytes)?;
            return Ok(replay);
        }
        Err(e) => e,
    };
    let (Some(Stop::At { at, why }), Some((p0, from))) = (stop_of(&e), range) else {
        return Err(e);
    };
    let base = state.origin.base;
    let place = place_of(bytes, from.saturating_sub(base), at - base)?;
    let position = p0 + (base + place.statement - from) as u64;
    let cut = base + place.cut;
    eprintln!(
        "spg-server: cutting the follower's log at offset {cut}: {}",
        refused(
            position,
            place.in_transaction || state.in_transaction(engine),
            &why
        )
    );
    let f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(cut as u64)?;
    f.sync_all()?;
    Err(std::io::Error::other(Stop::StartOver))
}

/// A start without `SPG_FOLLOW_OF` recovered the log at `path`, holding back
/// its end when `capped`. Where the primary's records in it are not all in
/// the engine, or a transaction of the primary's ends with this start,
/// following cannot go on behind them.
pub(crate) fn recovered_alone(
    path: &Path,
    engine: &Engine,
    state: &ReplayState,
    capped: bool,
) -> std::io::Result<()> {
    let whole = engine.wal_quarantine_count() == 0 && !state.in_transaction(engine) && !capped;
    if whole || crate::wal_file::followed::followed_range(path)?.is_none() {
        return Ok(());
    }
    eprintln!(
        "spg-server: this start does not hold all that the followed primary's log has here; \
         following it again will begin with a new copy of the primary"
    );
    crate::replication::position::ask_for_a_copy(path)
}

/// Where a record stands in the log.
#[derive(Debug, PartialEq)]
struct Place {
    /// The first byte of its statement, the records in front of it included.
    statement: usize,
    in_transaction: bool,
    /// The first byte of its transaction, or of the statement when it is in
    /// none or in one that began in front of the range.
    cut: usize,
}

/// The place of the record that holds byte `at` of `bytes`, whose followed
/// range starts at `from`.
fn place_of(bytes: &[u8], from: usize, at: usize) -> std::io::Result<Place> {
    let mut begun: BTreeMap<u32, usize> = BTreeMap::new();
    let (mut cur, mut statement, mut session) = (from, from, None);
    while let Some(rec) = next_record(&bytes[cur..])? {
        if rec.tag == Some(WAL_V3_TYPE_SESSION)
            && let Some((id, in_tx)) = rec.payload.split_first_chunk::<4>()
        {
            session = (in_tx != [0]).then_some(u32::from_le_bytes(*id));
        }
        let next = cur + rec.len;
        if at < next {
            let begin = session.and_then(|id| begun.get(&id).copied());
            return Ok(Place {
                statement,
                in_transaction: session.is_some(),
                cut: begin.unwrap_or(statement),
            });
        }
        if !is_statement_prefix(rec.tag) {
            if let Some(id) = session.take() {
                let sql = match rec.tag {
                    Some(tag) => statement_of_record(tag, rec.payload, cur)?.map(|(sql, _)| sql),
                    None => Some(String::from_utf8_lossy(rec.payload).into_owned()),
                };
                match sql.as_deref().map(crate::wal_tx_edge) {
                    Some(TxEdge::Opens) => drop(begun.insert(id, statement)),
                    Some(TxEdge::Closes) => drop(begun.remove(&id)),
                    Some(TxEdge::Neither) | None => {}
                }
            }
            statement = next;
        }
        cur = next;
    }
    Err(std::io::Error::other(format!(
        "no record of the followed log holds offset {at}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wal::encode_wal_record;
    use crate::wal_session::encode_session_prefix;

    /// The log of `(session, in its transaction, statement)`, and where each
    /// statement's records start.
    fn log(statements: &[(u32, bool, &str)]) -> (Vec<u8>, Vec<usize>) {
        let (mut bytes, mut starts) = (Vec::new(), Vec::new());
        for (id, in_tx, sql) in statements {
            starts.push(bytes.len());
            bytes.extend(encode_session_prefix(*id, *in_tx).unwrap());
            bytes.extend(encode_wal_record(sql).unwrap());
        }
        (bytes, starts)
    }

    #[test]
    fn what_is_in_front_of_a_refused_record_is_taken() {
        let e = refused(100, false, &"it collides");
        let front = |from, len| within(from, len).map(|(n, e)| (n, e.to_string()));
        assert_eq!(front(90, 20), Some((10, e.to_string())));
        assert_eq!(front(100, 1), Some((0, e.to_string())));
        assert_eq!(front(90, 10), None, "it is not there yet");
        assert_eq!(front(101, 20), None, "behind it");
        forget();
        assert_eq!(front(90, 20), None);
    }

    #[test]
    fn what_ends_by_itself_is_tried_again() {
        let again = |e: &EngineError| {
            let e = rejected("INSERT", e);
            (passes(&e, false), passes(&e, true))
        };
        let full = EngineError::Internal("temp run append: Io(\"no space left\")".into());
        let in_use = "database \"d\" is being accessed by other users";
        assert_eq!(again(&EngineError::LockWouldBlock), (true, true));
        assert_eq!(again(&full), (true, false));
        assert_eq!(
            again(&EngineError::Unsupported(in_use.into())),
            (true, false)
        );
        let collides = EngineError::Unsupported("relation \"x\" already exists".into());
        assert_eq!(again(&collides), (false, false));
    }

    #[test]
    fn the_cut_is_the_statement_or_its_whole_transaction() {
        let (bytes, starts) = log(&[
            (1, true, "BEGIN"),
            (1, true, "INSERT INTO a VALUES (1)"),
            (1, true, "COMMIT"),
            (2, true, "BEGIN"),
            (1, true, "BEGIN"),
            (3, false, "CREATE TABLE x (i int)"),
            (1, true, "INSERT INTO a VALUES (2)"),
            (2, true, "INSERT INTO b VALUES (1)"),
        ]);
        let place = |from: usize, i: usize| {
            // the statement's own record is behind the 14 bytes of its prefix
            place_of(&bytes, starts[from], starts[i] + 14).unwrap()
        };
        let at = |statement: usize, in_transaction, cut: usize| Place {
            statement: starts[statement],
            in_transaction,
            cut: starts[cut],
        };
        assert_eq!(place(0, 1), at(1, true, 0));
        assert_eq!(place(0, 5), at(5, false, 5));
        assert_eq!(place(0, 6), at(6, true, 4));
        assert_eq!(place(0, 7), at(7, true, 3));
        assert_eq!(place(4, 7), at(7, true, 7), "began in front of the range");
    }
}
