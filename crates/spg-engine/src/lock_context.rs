//! The CONTEXT PostgreSQL 18.6 gives a row-lock wait that fails, by a
//! lock timeout or a deadlock: `while updating tuple (0,2) in relation
//! "fb"`, `deleting` for a DELETE and `locking` for a locking read.

use alloc::string::String;

use spg_storage::row_header::{RelId, RowId};

use crate::Engine;
use crate::locks::LockMode;

/// The verb a wait for `mode` takes; `locking` for a locking read.
pub(crate) fn verb(mode: LockMode, locking: bool) -> &'static str {
    match (locking, mode) {
        (true, _) => "locking",
        (false, LockMode::Exclusive) => "deleting",
        (false, _) => "updating",
    }
}

impl Engine {
    /// The CONTEXT of waiting to `verb` row `rid` of relation `rel`.
    pub(crate) fn row_wait_context(&self, rel: RelId, rid: RowId, verb: &str) -> Option<String> {
        let t = self
            .active_catalog()
            .iter_tables()
            .find(|t| t.rel_id() == rel)?;
        let pos = t.rowids().iter().position(|r| *r == rid)?;
        let name = spg_sql::namespace::relname(&t.schema().name);
        Some(alloc::format!(
            "while {verb} tuple (0,{}) in relation \"{name}\"",
            pos + 1
        ))
    }

    /// The CONTEXT of the row-lock wait this session's statement is in,
    /// noted while it could read the catalog.
    pub fn lock_wait_context(&self) -> Option<String> {
        let waits = self.shared.waits.lock();
        waits
            .get(&self.session_id())
            .and_then(|w| w.context.clone())
    }
}
