//! A statement that reads as of its start while it writes: PostgreSQL 18.6
//! reads every part of a statement with a data-modifying WITH query, the
//! functions it calls too, by the snapshot taken when the statement began,
//! so what the WITH query writes shows only through its RETURNING.

use crate::{Engine, TxId};

impl Engine {
    /// `f`, its reads by the snapshot of now when `pin`.
    pub(crate) fn reading_as_of_now<T>(&mut self, pin: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.stmt_read_view.clone();
        let mut apart = None;
        if pin {
            self.stmt_read_view = Some(self.current_snapshot());
            apart = self.write_apart_from_view();
        }
        let out = f(self);
        self.stmt_read_view = outer;
        if let Some(apart) = apart {
            self.hand_back(apart);
        }
        out
    }

    /// In a transaction, the statement's writes from here carry a version of
    /// their own, which the view taken before does not count as the
    /// transaction's. Writing in place, it commits, or is taken back, with
    /// the savepoint it is nested in; on the transaction's own copy, which
    /// is rebased by the transaction's one version, it is handed back when
    /// the statement ends: `Some`.
    fn write_apart_from_view(&mut self) -> Option<(TxId, u64)> {
        let tx = self.own_open_tx()?;
        let v = self.begin_writer_version();
        let st = self.tx_catalogs.get_mut(&tx)?;
        st.place_savepoints.push((alloc::string::String::new(), v));
        (!st.in_place).then_some((tx, v))
    }

    /// The rows the statement's version `v` stamped, the transaction's from
    /// here, and the locks and claims it took, the savepoint's it is nested
    /// in or the transaction's: nothing releases `v` once it has ended, and
    /// a row it kept locked stopped every later writer of it for good; `v` ends.
    fn hand_back(&mut self, (tx, v): (TxId, u64)) {
        let own = self.tx_writer_versions.get(&tx).copied();
        if let (Some(own), Some(st)) = (own, self.tx_catalogs.get_mut(&tx)) {
            let mut parent = own;
            if let Some(at) = st.place_savepoints.iter().rposition(|(_, s)| *s == v) {
                st.place_savepoints.remove(at);
                parent = at.checked_sub(1).map_or(own, |i| st.place_savepoints[i].1);
            }
            self.shared.locks.lock().hand_over(v, parent);
            self.shared.fk_claims.lock().hand_over(v, parent);
            // a statement's own tables are on record only after it
            for name in &st.written_tables() {
                if let Some(t) = st.copy.catalog.get_by_key_mut(name) {
                    t.restamp(v, own);
                }
            }
        }
        self.abort_writer_version(v);
    }

    /// `f`, its reads seeing the statement's writes, as an AFTER trigger in
    /// PostgreSQL runs once the statement has.
    pub(crate) fn reading_latest<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let view = self.stmt_read_view.take();
        let out = f(self);
        self.stmt_read_view = view;
        out
    }
}

/// Whether the statement reading by a view (`own`, its writer version) has
/// already changed the row at `pos`: a row its WITH query updated still
/// shows, and is left as the WITH query made it, where PostgreSQL calls a
/// second change to one row in a statement unpredictable.
pub(crate) fn changed_here(table: &spg_storage::Table, pos: usize, own: Option<u64>) -> bool {
    own.is_some_and(|v| table.headers().get(pos).is_some_and(|h| h.xmax == v))
}

/// A row a trigger's statement updated or deleted carries the statement's
/// own version, which no write of the statement itself left there; writing
/// it again would revive or fork it, so PostgreSQL fails the statement.
/// `has_before`: the write fires BEFORE row triggers, which meet the row first.
pub(crate) fn unmodified_by_triggers(
    table: &spg_storage::Table,
    pos: usize,
    own: u64,
    has_before: bool,
) -> Result<(), crate::EngineError> {
    let what = if has_before {
        "updated"
    } else {
        "updated or deleted"
    };
    untouched(table, pos, own, what)
}

/// [`unmodified_by_triggers`] in the words of the write about to happen:
/// "updated" as a BEFORE trigger meets the row or an UPDATE writes it,
/// "deleted" as a DELETE removes it.
pub(crate) fn untouched(
    table: &spg_storage::Table,
    pos: usize,
    own: u64,
    what: &str,
) -> Result<(), crate::EngineError> {
    if table.headers().get(pos).is_none_or(|h| h.xmax != own) {
        return Ok(());
    }
    Err(crate::EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("27000"),
        message: alloc::format!(
            "tuple to be {what} was already modified by an operation triggered by the current \
             command\nHINT:  Consider using an AFTER trigger instead of a BEFORE trigger to \
             propagate changes to other rows."
        ),
    })
}

impl Engine {
    /// `run` (what an UPDATE's or DELETE's BEFORE row triggers queued),
    /// refused when it updated or deleted a row at `positions` the
    /// statement is about to write. A row the statement had already changed
    /// (its WITH query's) is not the triggers' doing.
    pub(crate) fn refusing_trigger_writes<T>(
        &mut self,
        (table, qualified): (&str, bool),
        positions: &[usize],
        run: impl FnOnce(&mut Self) -> Result<T, crate::EngineError>,
    ) -> Result<T, crate::EngineError> {
        let own = self.writer_version_for_current_stmt();
        let before: alloc::vec::Vec<usize> =
            match self.active_catalog().get_written(table, qualified) {
                Some(t) => (positions.iter().copied())
                    .filter(|p| changed_here(t, *p, Some(own)))
                    .collect(),
                None => alloc::vec::Vec::new(),
            };
        let out = run(self)?;
        if let Some(t) = self.active_catalog().get_written(table, qualified) {
            for &pos in positions.iter().filter(|p| !before.contains(p)) {
                unmodified_by_triggers(t, pos, own, true)?;
            }
        }
        Ok(out)
    }
}

impl crate::TxState {
    /// The tables a transaction wrote: those its statements named, and those
    /// its copy of the database changed besides (a view's base, a cascade's
    /// child, a trigger's target), which COMMIT must carry too.
    pub(crate) fn written_tables(&self) -> alloc::collections::BTreeSet<alloc::string::String> {
        let dirty = self.copy.catalog.dirty_tables().iter();
        dirty.chain(&self.touched_tables).cloned().collect()
    }

    /// The keys of the tables whose deferred PRIMARY KEY, UNIQUE and EXCLUDE
    /// constraints COMMIT reads: those the transaction wrote. In the replay of
    /// a log of a release before 9.2.0, those of them the names of its
    /// statements find along the path in force now, as that release looked
    /// them up at COMMIT. The path may be another session's there, so a name
    /// can find a table the transaction never wrote.
    pub(crate) fn commit_tables(
        &self,
        cat: &spg_storage::Catalog,
    ) -> alloc::collections::BTreeSet<alloc::string::String> {
        let written = self.written_tables();
        if !crate::replay_mode::older_release() {
            return written;
        }
        (self.stmt_names.iter())
            .filter_map(|n| cat.get(n))
            .map(|t| t.schema().name.clone())
            .filter(|key| written.contains(key))
            .collect()
    }

    /// The keys of the tables whose rows left for COMMIT it reads: all of
    /// them, and in such a replay only those of `tables`, which
    /// [`Self::commit_tables`] gave.
    pub(crate) fn commit_fk_tables(
        &self,
        tables: &alloc::collections::BTreeSet<alloc::string::String>,
    ) -> alloc::collections::BTreeSet<alloc::string::String> {
        let noted = self.deferred_fk_keys.keys().map(|(t, _)| t.clone());
        if crate::replay_mode::older_release() {
            noted.filter(|t| tables.contains(t)).collect()
        } else {
            noted.collect()
        }
    }
}
