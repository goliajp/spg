//! A transaction's snapshot shared with another: `pg_export_snapshot()`
//! registers it under an identifier until the exporting transaction ends,
//! and `SET TRANSACTION SNAPSHOT 'id'` makes a REPEATABLE READ or
//! SERIALIZABLE transaction read it, as `pg_dump --jobs` has its workers do.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::sync::Arc;

use crate::{Engine, EngineError, QueryResult, TxId};

/// What an exporting transaction saw, kept until it ends.
#[derive(Debug)]
pub(crate) struct Exported {
    catalog: spg_storage::Catalog,
    snapshot: spg_storage::snapshot::Snapshot,
    owner: TxId,
}

fn raised(code: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(code),
        message,
    }
}

/// PostgreSQL's identifier shape: two eight-digit hex numbers and a count.
fn well_formed(id: &str) -> bool {
    let mut parts = id.split('-');
    let hex8 = |p: Option<&str>| {
        p.is_some_and(|p| {
            p.len() == 8
                && p.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
        })
    };
    hex8(parts.next())
        && hex8(parts.next())
        && parts
            .next()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none()
}

impl Engine {
    /// `pg_export_snapshot()`: this transaction's snapshot under a new
    /// identifier. Outside a transaction block the snapshot ends with the
    /// statement, so nothing is kept for another to import.
    pub(crate) fn export_snapshot(&self) -> String {
        let seq = self
            .shared
            .exported_seq
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed)
            + 1;
        let id = alloc::format!("{:08X}-{:08X}-1", self.session_id(), seq);
        if let Some(owner) = self.current_tx.filter(|t| self.tx_catalogs.contains_key(t)) {
            let exported = Exported {
                // the importer reads this copy, which no vacuum touches: a
                // floor held late, for a view the statement took before
                // others committed and vacuumed, loses it no row
                catalog: self.active_catalog().clone(),
                snapshot: self.kept_snapshot(owner),
                owner,
            };
            self.shared
                .exported_snapshots
                .lock()
                .insert(id.clone(), exported);
        }
        id
    }

    /// The snapshots transaction `tx` exported, which end with it; whether
    /// there were any.
    pub(crate) fn forget_exported_snapshots(&self, tx: TxId) -> bool {
        let mut exported = self.shared.exported_snapshots.lock();
        let before = exported.len();
        exported.retain(|_, e| e.owner != tx);
        exported.len() < before
    }

    /// `SET TRANSACTION SNAPSHOT 'id'`, refused as PostgreSQL 18.6 refuses it.
    pub(crate) fn exec_set_transaction_snapshot(
        &mut self,
        id: &str,
    ) -> Result<QueryResult, EngineError> {
        use spg_sql::ast::IsolationLevel as L;
        let open = self.current_tx.filter(|t| self.tx_catalogs.contains_key(t));
        if open.is_none() {
            self.warning("SET TRANSACTION can only be used in transaction blocks".into());
        }
        let state = open.and_then(|t| self.tx_catalogs.get(&t));
        let isolation = state.map_or_else(|| self.default_isolation_level(), |st| st.isolation);
        if !matches!(isolation, L::RepeatableRead | L::Serializable) {
            return Err(raised(
                "0A000",
                "a snapshot-importing transaction must have isolation level SERIALIZABLE or \
                 REPEATABLE READ"
                    .into(),
            ));
        }
        let Some(tx) = open else {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        };
        if state.is_some_and(|st| st.stmts_run > 0) {
            return Err(raised(
                "25001",
                "SET TRANSACTION SNAPSHOT must be called before any query".into(),
            ));
        }
        if !well_formed(id) {
            return Err(raised(
                "22023",
                alloc::format!("invalid snapshot identifier: \"{id}\""),
            ));
        }
        let (catalog, mut snapshot) = match self.shared.exported_snapshots.lock().get(id) {
            // held here before the exporter, which this lock keeps from
            // ending, lets go
            Some(e) => {
                self.hold_floor(tx, e.snapshot.oldest_active);
                (e.catalog.clone(), e.snapshot.clone())
            }
            None => {
                return Err(raised(
                    "42704",
                    alloc::format!("snapshot \"{id}\" does not exist"),
                ));
            }
        };
        let st = self.tx_catalogs.get_mut(&tx).expect("open");
        // the rows this transaction writes stay its own
        if let Some(own) = &st.cached_snapshot {
            snapshot.tx_id = own.tx_id;
            snapshot.own_also = own.own_also.clone();
        }
        st.copy.aligned = Arc::new(catalog.clone());
        st.copy.catalog = catalog;
        st.copy.catalog.clear_dirty_tables();
        st.cached_snapshot = Some(snapshot);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}
