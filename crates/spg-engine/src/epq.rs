//! 9.2.0 — the rows a READ COMMITTED statement re-checks after it waited.
//!
//! A write (or a locking read) that meets a row another transaction is
//! changing waits for that transaction and then runs again under a new
//! snapshot. Run again as it was, it saw rows its first run could not see:
//! measured against PostgreSQL 18 with session A inserting row 1 and
//! updating row 0 in an open transaction, and session B running
//! `UPDATE t SET v = v + 100` meanwhile, PostgreSQL ends `0:105 1:1` and SPG
//! ended `0:105 1:101` — B also changed the row A inserted. The same for
//! `DELETE` and `SELECT … FOR UPDATE`, with or without a WHERE.
//!
//! PostgreSQL re-checks only the rows the statement's own snapshot
//! matched: each one another transaction changed is taken at its newest
//! version and tested again; a row the snapshot never saw is not a
//! candidate. Here the first run notes the RowIds of the row versions it
//! matched, and a run after the wait keeps only those versions and the
//! ones UPDATEs replaced them with (`RowHeader::next`), tested by the same
//! WHERE. A row the other transaction deleted has no newer version, so a
//! row it then inserted with the same key is not taken for it: measured
//! with A deleting and re-inserting key 0, PostgreSQL ends `UPDATE 1`,
//! `0:50 2:102`, and keys alone gave `UPDATE 2`, `0:150 2:102`.
//!
//! What a statement noted belongs to its session, and within it to the
//! transaction block it runs in: the engine is shared, and another
//! statement runs between the wait and the run after it. Not to the
//! transaction id alone — a host gives an autocommit statement a fresh
//! one on every try.
//!
//! And within the statement to the one read that matched them
//! ([`HostPick`]): a WITH query or a partition's leaf picks rows of its own,
//! and with `UPDATE … WHERE id = 1` in a WITH query and `… WHERE id = 250`
//! beside it, the rows noted for 250 kept the other from writing row 1.
//!
//! A statement of a body, a trigger or a rule notes nothing and runs again
//! as it is: what the body did before is done again too, and may give it
//! other rows. So it also changes the rows committed while it waited, which
//! PostgreSQL's, going on where it waited, does not.

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use spg_sql::ast::Statement;
use spg_storage::Table;
use spg_storage::row_header::{NewerVersion, RowId};

use crate::{CancelToken, EngineError, QueryResult};

/// Whose statement noted the rows: its session, and the transaction block
/// it runs in (`None` outside one).
pub(crate) type EpqOwner = (u32, Option<crate::TxId>);

/// Which of the host's statement's reads that pick rows to write or lock
/// one is, counted from 0; `None` for one a statement inside it makes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HostPick(Option<u32>);

/// What the statements that wait noted, and where the running one is.
#[derive(Debug, Default)]
pub(crate) struct Epq {
    noted: hashbrown::HashMap<EpqOwner, BTreeMap<u32, Vec<EpqRows>>>,
    picks: AtomicU32,
    /// how many statements of bodies, triggers and rules run now, one inside
    /// the other
    pub(crate) inside: u32,
}

/// The row versions the first run of one read matched, on its table.
#[derive(Debug)]
pub(crate) struct EpqRows {
    table: String,
    rows: hashbrown::HashSet<RowId>,
    /// the RowIds given out while the statement's own rules ran in this run:
    /// past the first, up to the second
    by_rules: Option<(u64, u64)>,
}

impl EpqRows {
    /// Keep the candidates of `table` that are a version the first run
    /// matched, one an UPDATE replaced such a version with, or a row the
    /// statement's own rules just inserted: they run ahead of it, and it
    /// reads what they wrote. A row a trigger inserted ahead it does not.
    pub(crate) fn retain<T>(
        &self,
        table: &Table,
        candidates: &mut Vec<T>,
        pos: impl Fn(&T) -> usize,
    ) {
        let links: hashbrown::HashMap<RowId, NewerVersion> = table.update_links().collect();
        let mut kept = self.rows.clone();
        if let Some((from, to)) = self.by_rules {
            // a version that replaced another is of a row that was there
            let replacing: hashbrown::HashSet<RowId> = (links.values())
                .filter_map(|next| match next {
                    NewerVersion::At(new) => Some(*new),
                    NewerVersion::Unknown => None,
                })
                .collect();
            let made = |r: &RowId| r.0 > from && r.0 <= to && !replacing.contains(r);
            kept.extend(table.rowids().iter().copied().filter(made));
        }
        for rid in kept.clone() {
            let mut at = rid;
            while let Some(&next) = links.get(&at) {
                let NewerVersion::At(next) = next else {
                    // too far on to follow: the plain re-run, as before rows
                    // were followed at all
                    return;
                };
                if !kept.insert(next) {
                    break;
                }
                at = next;
            }
        }
        let rowids = table.rowids();
        candidates.retain(|c| rowids.get(pos(c)).is_some_and(|r| kept.contains(r)));
    }
}

impl crate::Engine {
    /// A statement a host asked for starts; whether it is one, and not an
    /// EXECUTE's inside a body.
    pub(crate) fn epq_statement_starts(&mut self) -> bool {
        let hosts = self.epq.inside == 0;
        if hosts {
            *self.epq.picks.get_mut() = 0;
        }
        hosts
    }

    /// Run a statement of a body, a trigger or a rule.
    pub(crate) fn execute_inside(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.run_inside(|e| e.execute_stmt_with_cancel(stmt, cancel))
    }

    /// Run `f` as a part of the running statement: what it writes or locks
    /// takes no turn among the host's picks.
    pub(crate) fn run_inside<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.epq.inside += 1;
        let r = f(self);
        self.epq.inside -= 1;
        r
    }

    /// Run the rules' commands of the statement that picks its rows next.
    pub(crate) fn run_rules_ahead<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.mark_rule_rows(false);
        let r = f(self);
        self.mark_rule_rows(true);
        r
    }

    /// Note, on the tables a run before the wait noted, the last RowId given
    /// out before the statement's rules run, or after.
    fn mark_rule_rows(&mut self, ran: bool) {
        if self.epq.inside > 0 || self.epq.noted.is_empty() {
            return;
        }
        let owner = self.epq_owner();
        let Some(mut picks) = self.epq.noted.remove(&owner) else {
            return;
        };
        for noted in picks.values_mut().flatten() {
            let table = crate::partition::keyed(self.active_catalog(), &noted.table);
            let last = table.and_then(|t| t.rowids().iter().map(|r| r.0).max());
            let last = last.unwrap_or(0);
            let before = noted.by_rules.filter(|_| ran);
            noted.by_rules = Some((before.map_or(last, |(from, _)| from), last));
        }
        self.epq.noted.insert(owner, picks);
    }

    /// The calling UPDATE, DELETE or locking SELECT picks its rows now.
    /// Asked once by each: the runs of a host's statement count alike.
    pub(crate) fn host_pick(&self) -> HostPick {
        let hosts = self.epq.inside == 0;
        HostPick(hosts.then(|| self.epq.picks.fetch_add(1, Ordering::Relaxed)))
    }

    /// The statement is about to wait (`err` is `LockWouldBlock`) on its
    /// first run: remember the rows `pick` matched, at `positions` of the
    /// table it names.
    pub(crate) fn note_epq_rows(
        &mut self,
        pick: HostPick,
        table: &str,
        qualified: bool,
        positions: impl IntoIterator<Item = usize>,
        err: &EngineError,
    ) {
        let HostPick(Some(nth)) = pick else {
            return;
        };
        if !matches!(err, EngineError::LockWouldBlock) {
            return;
        }
        if !matches!(
            self.current_isolation_level(),
            spg_sql::ast::IsolationLevel::ReadCommitted
                | spg_sql::ast::IsolationLevel::ReadUncommitted
        ) {
            return;
        }
        let Some(t) = self.active_catalog().get_written(table, qualified) else {
            return;
        };
        if self.epq_rows(pick, t).is_some() {
            return;
        }
        let rowids = t.rowids();
        let mut rows: hashbrown::HashSet<RowId> = positions
            .into_iter()
            .filter_map(|p| rowids.get(p).copied())
            .collect();
        // a version a trigger of this statement wrote is gone by the next
        // run, which writes another: the row is known by the one it replaced
        let replaced: hashbrown::HashMap<RowId, RowId> = (t.update_links())
            .filter_map(|(old, new)| match new {
                NewerVersion::At(new) => Some((new, old)),
                NewerVersion::Unknown => None,
            })
            .collect();
        for mut at in rows.clone() {
            while let Some(&old) = replaced.get(&at)
                && rows.insert(old)
            {
                at = old;
            }
        }
        let table = t.schema().name.clone();
        let owner = self.epq_owner();
        let noted = self.epq.noted.entry(owner).or_default();
        noted.entry(nth).or_default().push(EpqRows {
            table,
            rows,
            by_rules: None,
        });
        // the version an UPDATE replaced a matched row with is reclaimable
        // once that transaction commits, before this statement runs again;
        // measured with a VACUUM in between, the row was not updated at all
        let floor = self.vacuum_oldest_active();
        self.edit_epq_floors(|f| {
            f.insert(owner, floor);
        });
    }

    fn any_epq_floor(&self) -> bool {
        (self.shared.epq_floors_len).load(core::sync::atomic::Ordering::Acquire) != 0
    }

    /// The lowest vacuum floor a statement waiting to run again needs kept.
    pub(crate) fn epq_floor(&self) -> Option<u64> {
        if !self.any_epq_floor() {
            return None;
        }
        self.shared.epq_floors.lock().values().min().copied()
    }

    fn edit_epq_floors(&self, edit: impl FnOnce(&mut alloc::collections::BTreeMap<EpqOwner, u64>)) {
        let mut floors = self.shared.epq_floors.lock();
        edit(&mut floors);
        (self.shared.epq_floors_len).store(floors.len(), core::sync::atomic::Ordering::Release);
    }

    fn epq_owner(&self) -> EpqOwner {
        (self.session_id(), self.own_open_tx())
    }

    /// The rows of `table` the first run of `pick` matched, if this is a
    /// run after its wait.
    pub(crate) fn epq_rows(&self, pick: HostPick, table: &Table) -> Option<&EpqRows> {
        let of = &table.schema().name;
        (self.epq_tables(pick)?.iter()).find(|noted| noted.table == *of)
    }

    /// The rows the first run of `pick` matched, for each table it read.
    fn epq_tables(&self, pick: HostPick) -> Option<&[EpqRows]> {
        if self.epq.noted.is_empty() {
            return None;
        }
        let noted = self.epq.noted.get(&self.epq_owner())?.get(&pick.0?)?;
        Some(noted)
    }

    /// The rows of `table` a pick over several tables read, by position:
    /// after a wait, those its first run matched, and none of a table it
    /// matched none in.
    pub(crate) fn epq_retain<T>(
        &self,
        pick: HostPick,
        (table, qualified): (&str, bool),
        read: &mut Vec<T>,
        pos: impl Fn(&T) -> usize,
    ) {
        if self.epq_tables(pick).is_none() {
            return;
        }
        let Some(t) = self.active_catalog().get_written(table, qualified) else {
            return;
        };
        match self.epq_rows(pick, t) {
            Some(noted) => noted.retain(t, read, pos),
            None => read.clear(),
        }
    }

    /// The calling statement is done waiting: it ran, or failed for
    /// another reason.
    pub(crate) fn clear_epq(&mut self) {
        if !self.epq.noted.is_empty() {
            let owner = self.epq_owner();
            self.epq.noted.remove(&owner);
        }
        if self.any_epq_floor() {
            let owner = self.epq_owner();
            self.edit_epq_floors(|f| {
                f.remove(&owner);
            });
        }
    }

    /// The statement of the calling session gave up waiting; `tx` is the
    /// transaction block it ran in, if any.
    pub(crate) fn clear_epq_after_failed_wait(&mut self, tx: Option<crate::TxId>) {
        let session = self.session_id();
        self.epq.noted.remove(&(session, tx));
        self.edit_epq_floors(|f| {
            f.remove(&(session, tx));
        });
    }

    /// The session is gone, and with it whatever its statements noted.
    pub(crate) fn clear_epq_of_session(&mut self, session: u32) {
        self.epq.noted.retain(|(s, _), _| *s != session);
        self.edit_epq_floors(|f| f.retain(|(s, _), _| *s != session));
    }
}
