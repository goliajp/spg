//! A statement that reads as of its start while it writes: PostgreSQL 18.6
//! reads every part of a statement with a data-modifying WITH query, the
//! functions it calls too, by the snapshot taken when the statement began,
//! so what the WITH query writes shows only through its RETURNING.

use crate::Engine;

impl Engine {
    /// `f`, its reads by the snapshot of now when `pin`.
    pub(crate) fn reading_as_of_now<T>(&mut self, pin: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.stmt_read_view.clone();
        if pin {
            self.stmt_read_view = Some(self.current_snapshot());
        }
        let out = f(self);
        self.stmt_read_view = outer;
        out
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
