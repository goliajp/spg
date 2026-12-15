//! 9.2.0 — a publisher sends its subscribers whole committed transactions.
//!
//! The publisher forwarded a WAL record when it could name the table the
//! record writes. BEGIN, COMMIT and ROLLBACK name none, so they were
//! filtered out, and the statements between them reached the subscriber
//! as autocommit writes: a transaction the publisher rolled back was
//! applied there anyway (measured: the publisher held `2 3 99`, the
//! subscriber `1 2 3 99`). Session settings were filtered out the same
//! way, so a statement that relied on its session's `search_path` ran in the subscriber's.
//!
//! The decoder here reads the log the way recovery does — by session and
//! transaction (`wal_session`) — and hands on UNITS: an autocommit
//! statement, or a committed transaction whole (its BEGIN, the
//! statements the publication covers, its COMMIT). A transaction that
//! rolls back, or whose session ends or whose server restarts before it
//! commits, sends nothing. Session settings always go (they change no
//! data), and a session's image goes before its first unit on a stream.
//!
//! Where to resume is a COMMIT position: after each record the publisher
//! says every unit that committed up to there has been sent or dropped.
//! On reconnect it decodes the log from its start again — which is what
//! reconstructs the transactions still open at the resume point — and
//! sends only units that commit after it. PostgreSQL's logical decoding
//! behaves this way: changes are sent at commit, in commit order, and a
//! restart skips what the subscriber confirmed.
//!
//! A table whose rows the subscriber copied at a later position than the
//! one it resumes from is LATE (`PublicationFilter::late_at`): what a
//! transaction that committed at or before the copy did to it is in the
//! copy already, and is left out of its unit; the rest of the unit goes.

use std::collections::{BTreeMap, BTreeSet};

use crate::replication::{CatalogTables, OwnerKind, PublicationFilter, extract_owner_from_sql};
use crate::wal::RawRecord;
use crate::wal_session::{
    WAL_V3_TYPE_ROW_CHANGES, WAL_V3_TYPE_RUN_START, WAL_V3_TYPE_SESSION, WAL_V3_TYPE_SESSION_CLOSE,
    WAL_V3_TYPE_SESSION_OPEN, WAL_V3_TYPE_TARGET,
};

/// A session's transaction being collected: the records to send if it commits.
#[derive(Default)]
struct OpenTx {
    /// The records, each run with the copy position of the late table it
    /// writes (sent only if the transaction commits past it), if any.
    pieces: Vec<(Option<u64>, Vec<u8>)>,
    /// Whether anything worth sending is in it: a statement the
    /// publication covers on a table that is not late, or a session
    /// setting (which outlives the transaction). One that wrote only other
    /// tables sends nothing.
    worth_sending: bool,
    /// Its settings, by name, for the session's description if it
    /// commits.
    settings: Vec<(Setting, Vec<u8>)>,
}

/// What a session's settings are at a point of the log, for a stream
/// that joins there: its `SESSION_OPEN`, then the settings changed since
/// that are still in force, one record per name. A subscriber that first
/// hears from a session after it ran `SET search_path = a` needs that
/// `SET` as much as the image before it; it was sent the image alone, and
/// applied the session's writes in the default search path (`relation "t"
/// does not exist`).
#[derive(Default)]
struct Description {
    open: Vec<u8>,
    reset_all: Vec<u8>,
    settings: BTreeMap<String, Vec<u8>>,
}

impl Description {
    fn apply(&mut self, setting: Setting, record: Vec<u8>) {
        match setting {
            Setting::Local => {}
            Setting::ResetAll => {
                self.settings.clear();
                self.reset_all = record;
            }
            Setting::Named(name) => {
                self.settings.insert(name, record);
            }
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = self.open.clone();
        out.extend_from_slice(&self.reset_all);
        for r in self.settings.values() {
            out.extend_from_slice(r);
        }
        out
    }
}

/// What a `SET` / `RESET` changes, for [`Description`].
enum Setting {
    /// `SET LOCAL`: nothing after its transaction.
    Local,
    ResetAll,
    Named(String),
}

fn setting_of(sql: &str) -> Setting {
    // 9.2.0 — `SELECT set_config('name', value, is_local)` is SET in
    // function form (logged since it has to survive a crash).
    if let Some(args) = set_config_args(sql) {
        return match args.as_slice() {
            [_, _, local] if matches!(local.as_str(), "true" | "t" | "on" | "yes") => {
                Setting::Local
            }
            [name, ..] => Setting::Named(name.clone()),
            [] => Setting::Named(String::new()),
        };
    }
    let mut words = sql
        .split(|c: char| c.is_ascii_whitespace() || c == '=' || c == ';')
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase);
    let verb = words.next().unwrap_or_default();
    let mut name = words.next().unwrap_or_default();
    if verb == "set" && name == "local" {
        return Setting::Local;
    }
    if verb == "set" && name == "session" {
        name = words.next().unwrap_or_default();
    }
    if verb == "reset" && name == "all" {
        return Setting::ResetAll;
    }
    Setting::Named(name)
}

pub(crate) struct LogicalDecoder {
    filter: PublicationFilter,
    /// Units that committed at or before this publisher offset were sent
    /// on an earlier stream.
    confirmed: u64,
    /// The prefix records seen since the last statement, in log order.
    prefix: Vec<u8>,
    /// The session (and whether in its transaction) the next statement
    /// belongs to; `None` for an untagged record.
    session: Option<(u32, bool)>,
    /// The table the next statement writes, when the log says
    /// (`WAL_V3_TYPE_TARGET`); otherwise its spelling decides.
    target: Option<String>,
    /// Each session's description at the point decoded to.
    images: BTreeMap<u32, Description>,
    /// Sessions whose image has gone out on this stream.
    sent_images: BTreeSet<u32>,
    txs: BTreeMap<u32, OpenTx>,
    /// A DDL statement went by since the filter last read the catalog.
    catalog_changed: bool,
}

/// The publisher's tables as they are now, for the filter to read again.
pub(crate) type Catalog<'a> = &'a dyn Fn() -> Option<CatalogTables>;

impl LogicalDecoder {
    pub(crate) fn new(filter: PublicationFilter, confirmed: u64) -> Self {
        Self {
            filter,
            confirmed,
            prefix: Vec::new(),
            session: None,
            target: None,
            images: BTreeMap::new(),
            sent_images: BTreeSet::new(),
            txs: BTreeMap::new(),
            catalog_changed: false,
        }
    }

    /// Have the filter read the catalog again when a DDL statement went by
    /// and `owner` names a table it does not know (renamed, moved or made
    /// since): the write was made after the DDL, so the catalog has it.
    fn know(&mut self, owner: &str, catalog: Catalog<'_>) {
        if self.catalog_changed && !self.filter.knows(owner) {
            self.catalog_changed = false;
            if let Some(tables) = catalog() {
                self.filter.read_catalog(tables);
            }
        }
    }

    /// Take the record `raw` (whose bytes end at publisher offset `end`)
    /// and return the unit it completes, if one is to be sent.
    pub(crate) fn feed(
        &mut self,
        rec: &RawRecord<'_>,
        raw: &[u8],
        end: u64,
        catalog: Catalog<'_>,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let statement = match rec.tag {
            None => Some(
                core::str::from_utf8(rec.payload)
                    .map_err(|_| std::io::Error::other("non-UTF-8 SQL in WAL record"))?
                    .to_string(),
            ),
            Some(tag) => crate::wal::statement_of_record(tag, rec.payload, 0)?.map(|(sql, _)| sql),
        };
        let Some(sql) = statement else {
            self.bookkeeping(rec, raw, catalog)?;
            return Ok(None);
        };
        let mut unit = core::mem::take(&mut self.prefix);
        unit.extend_from_slice(raw);
        let owner = match (self.target.take(), extract_owner_from_sql(&sql)) {
            (_, OwnerKind::Skip) => {
                self.catalog_changed |= is_ddl(&sql);
                None
            }
            (Some(key), OwnerKind::Dml(_)) => Some(key),
            (None, OwnerKind::Dml(owner)) => Some(owner),
        };
        if let Some(o) = owner.as_deref() {
            self.know(o, catalog);
        }
        let covered = owner
            .as_deref()
            .is_some_and(|o| self.filter.accepts_owner(o));
        let late = owner.as_deref().and_then(|o| self.filter.late_at(o));
        let session_setting = is_session_setting(&sql);
        let fresh = end > self.confirmed;
        match self.session.take() {
            Some((s, true)) => {
                let edge = crate::wal_tx_edge(&sql);
                if edge == crate::TxEdge::Opens {
                    self.txs.insert(
                        s,
                        OpenTx {
                            pieces: vec![(None, unit)],
                            ..OpenTx::default()
                        },
                    );
                    return Ok(None);
                }
                if edge == crate::TxEdge::Closes {
                    let tx = self.txs.remove(&s).unwrap_or_default();
                    if is_rollback(&sql) {
                        return Ok(None);
                    }
                    let goes = |late: &Option<u64>| late.is_none_or(|at| end > at);
                    let late_goes = tx.pieces.iter().any(|(l, _)| l.is_some() && goes(l));
                    let out = ((tx.worth_sending || late_goes) && fresh).then(|| {
                        let mut out = self.image_for(s);
                        for (_, piece) in tx.pieces.iter().filter(|(l, _)| goes(l)) {
                            out.extend_from_slice(piece);
                        }
                        out.extend_from_slice(&unit);
                        out
                    });
                    for (setting, record) in tx.settings {
                        self.images.entry(s).or_default().apply(setting, record);
                    }
                    return Ok(out);
                }
                if covered || session_setting {
                    let tx = self.txs.entry(s).or_default();
                    let late = late.filter(|_| covered);
                    tx.worth_sending |= late.is_none();
                    tx.pieces.push((late, unit));
                    if session_setting {
                        tx.settings.push((setting_of(&sql), outside_tx(s, raw)?));
                    }
                }
                Ok(None)
            }
            Some((s, false)) => {
                let covered = covered && late.is_none_or(|at| end > at);
                let out = (fresh && (covered || session_setting)).then(|| {
                    let mut out = self.image_for(s);
                    out.extend_from_slice(&unit);
                    out
                });
                if session_setting {
                    let record = outside_tx(s, raw)?;
                    self.images
                        .entry(s)
                        .or_default()
                        .apply(setting_of(&sql), record);
                }
                Ok(out)
            }
            None => {
                let covered = covered && late.is_none_or(|at| end > at);
                Ok((fresh && (covered || session_setting)).then_some(unit))
            }
        }
    }

    /// A record that carries no statement.
    fn bookkeeping(
        &mut self,
        rec: &RawRecord<'_>,
        raw: &[u8],
        catalog: Catalog<'_>,
    ) -> std::io::Result<()> {
        let session_of = |p: &[u8]| -> std::io::Result<u32> {
            let id = p
                .get(..4)
                .ok_or_else(|| std::io::Error::other("short session record"))?;
            Ok(u32::from_le_bytes(id.try_into().expect("four bytes")))
        };
        match rec.tag {
            Some(WAL_V3_TYPE_SESSION_OPEN) => {
                let s = session_of(rec.payload)?;
                self.txs.remove(&s);
                self.sent_images.remove(&s);
                self.images.insert(
                    s,
                    Description {
                        open: raw.to_vec(),
                        ..Description::default()
                    },
                );
            }
            Some(WAL_V3_TYPE_SESSION) => {
                let s = session_of(rec.payload)?;
                let in_tx = rec.payload.get(4).is_some_and(|b| *b != 0);
                self.session = Some((s, in_tx));
                self.prefix.extend_from_slice(raw);
            }
            Some(WAL_V3_TYPE_SESSION_CLOSE) => {
                let s = session_of(rec.payload)?;
                self.txs.remove(&s);
                self.images.remove(&s);
                self.sent_images.remove(&s);
            }
            Some(WAL_V3_TYPE_RUN_START) => {
                self.txs.clear();
                self.images.clear();
                self.sent_images.clear();
            }
            Some(
                crate::wal::WAL_V3_TYPE_VOLATILE_INPUTS
                | crate::wal::WAL_V3_TYPE_SESSION_READS
                | crate::wal::WAL_V3_TYPE_COMMIT_LIMIT,
            ) => self.prefix.extend_from_slice(raw),
            Some(WAL_V3_TYPE_TARGET) => {
                self.target = Some(
                    core::str::from_utf8(rec.payload)
                        .map_err(|_| std::io::Error::other("non-UTF-8 table key in WAL"))?
                        .to_string(),
                );
                self.prefix.extend_from_slice(raw);
            }
            // 9.2.0 (S1) — a transaction's rows: the published tables' go
            // with it, the rest are left out.
            Some(WAL_V3_TYPE_ROW_CHANGES) => {
                let prefix = core::mem::take(&mut self.prefix);
                let Some((s, true)) = self.session.take() else {
                    return Ok(());
                };
                let tables = spg_storage::keyed_redo::decode_keyed_changes(rec.payload)
                    .map_err(|e| std::io::Error::other(format!("row changes in WAL: {e}")))?;
                for t in &tables {
                    self.know(&t.table, catalog);
                }
                let kept: Vec<_> = tables
                    .iter()
                    .filter(|t| self.filter.accepts_owner(&t.table))
                    .cloned()
                    .collect();
                if kept.is_empty() {
                    return Ok(());
                }
                // runs of tables alike in lateness, in the record's order
                let mut runs: Vec<(Option<u64>, Vec<_>)> = Vec::new();
                for t in kept {
                    let late = self.filter.late_at(&t.table);
                    match runs.last_mut() {
                        Some((l, run)) if *l == late => run.push(t),
                        _ => runs.push((late, vec![t])),
                    }
                }
                let tx = self.txs.entry(s).or_default();
                if let [(None, run)] = runs.as_slice()
                    && run.len() == tables.len()
                {
                    let mut piece = prefix;
                    piece.extend_from_slice(raw);
                    tx.pieces.push((None, piece));
                    tx.worth_sending = true;
                    return Ok(());
                }
                for (late, run) in runs {
                    tx.worth_sending |= late.is_none();
                    let piece = crate::wal_session::encode_row_changes(s, &run, None)?;
                    tx.pieces.push((late, piece));
                }
            }
            // Durability markers carry nothing a subscriber applies.
            _ => {}
        }
        Ok(())
    }

    /// The session's description, when it has not gone out on this
    /// stream yet.
    fn image_for(&mut self, s: u32) -> Vec<u8> {
        match self.images.get(&s) {
            Some(d) if self.sent_images.insert(s) => d.bytes(),
            _ => Vec::new(),
        }
    }
}

/// A setting's statement record, as a record of session `s` outside any
/// transaction (it may have run inside one that has since committed).
fn outside_tx(s: u32, raw: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = crate::wal_session::encode_session_prefix(s, false)?;
    out.extend_from_slice(raw);
    Ok(out)
}

/// `CREATE` / `ALTER` / `DROP` — a statement that may change which table a
/// name is.
fn is_ddl(sql: &str) -> bool {
    let first = spg_sql::tx_control::head_word(sql);
    ["create", "alter", "drop"]
        .iter()
        .any(|w| first.eq_ignore_ascii_case(w))
}

/// `SET` / `RESET` — a statement that changes its session and no data.
fn is_session_setting(sql: &str) -> bool {
    let first = spg_sql::tx_control::head_word(sql);
    first.eq_ignore_ascii_case("set")
        || first.eq_ignore_ascii_case("reset")
        || set_config_args(sql).is_some()
}

/// The arguments of the `set_config(...)` call in `sql`, split at commas.
fn set_config_args(sql: &str) -> Option<Vec<String>> {
    let lower = sql.to_ascii_lowercase();
    let at = lower.find("set_config(")? + "set_config(".len();
    let end = at + lower[at..].find(')')?;
    Some(
        lower[at..end]
            .split(',')
            .map(|a| a.trim().trim_matches('\'').to_string())
            .collect(),
    )
}

fn is_rollback(sql: &str) -> bool {
    let c = spg_sql::tx_control::tx_control(sql);
    matches!(c, Some(spg_sql::tx_control::TxControl::Rollback { .. }))
}
