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
    /// here; `v` ends.
    fn hand_back(&mut self, (tx, v): (TxId, u64)) {
        let own = self.tx_writer_versions.get(&tx).copied();
        if let (Some(own), Some(st)) = (own, self.tx_catalogs.get_mut(&tx)) {
            if let Some(at) = st.place_savepoints.iter().rposition(|(_, s)| *s == v) {
                st.place_savepoints.remove(at);
            }
            // a statement's own tables are on record only after it
            for name in &st.written_tables() {
                if let Some(t) = st.catalog.get_mut(name) {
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

impl crate::TxState {
    /// The tables a transaction wrote: those its statements named, and those
    /// its copy of the database changed besides (a view's base, a cascade's
    /// child, a trigger's target), which COMMIT must carry too.
    pub(crate) fn written_tables(&self) -> alloc::collections::BTreeSet<alloc::string::String> {
        let dirty = self.catalog.dirty_tables().iter();
        dirty.chain(&self.touched_tables).cloned().collect()
    }
}
