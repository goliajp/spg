//! v7.37.15 (Phase D) — vacuum primitives.
//!
//! ## What this does
//!
//! Once Phase C wires DELETE / UPDATE through `mark_row_deleted`,
//! tombstoned rows accumulate in the table physically: the `xmax`
//! field records "this row was deleted by tx V", but the row's
//! storage stays so concurrent readers holding older snapshots
//! still see it.
//!
//! Vacuum reclaims those rows once **every** live snapshot can no
//! longer see them: a row is safely reclaimable when
//!     row.xmax != XMAX_ALIVE  &&  row.xmax < oldest_active_snapshot
//! — the version that deleted it is older than the oldest reader's
//! snapshot, so no reader can still observe the row.
//!
//! ## Layered primitives
//!
//! This module ships:
//!
//! - [`VacuumReport`] — per-pass result (dry-run friendly: counts
//!   reclaimable rows without mutating).
//! - [`Table::reclaimable_rows`] / [`Table::vacuum`] — the
//!   single-table reclaim pass.
//! - [`Catalog::vacuum_all`] — fleet-wide pass over every user
//!   table.
//!
//! Vacuum is intentionally NOT a background thread at this layer.
//! Hosts (spg-embedded / spg-server) wire their own thread that
//! periodically calls `Catalog::vacuum_all` under the engine write
//! lock; the storage primitives just describe what to do per pass.
//! That keeps the storage crate `#![no_std]` (vacuum-as-thread
//! needs `std::thread`) and lets hosts pick their cadence /
//! cost-yield policy.

use core::sync::atomic::Ordering;

use crate::row_header::{RowHeader, RowId, XMAX_ALIVE};
use crate::{PersistentVec, Table, row_body_encoded_len};

/// Per-vacuum-pass report. Used by hosts to emit metrics + drive
/// adaptive cadence (more dead rows ⇒ run more often).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VacuumReport {
    /// Number of rows physically reclaimed in this pass. `0` is the
    /// expected steady state once vacuum keeps up with the delete
    /// rate.
    pub rows_reclaimed: u64,
    /// Number of rows examined (== `headers.len()` at pass entry).
    /// Hosts compare this against `rows_reclaimed` to know the
    /// dead-fraction ratio per table.
    pub rows_examined: u64,
    /// Per-table breakdown for fleet passes. Empty for single-table
    /// passes.
    pub per_table: alloc::vec::Vec<(alloc::string::String, u64)>,
}

impl VacuumReport {
    /// Combine two reports. Used by the fleet pass to fold per-table
    /// reports into the rollup.
    pub fn merge(&mut self, other: VacuumReport) {
        self.rows_reclaimed += other.rows_reclaimed;
        self.rows_examined += other.rows_examined;
        self.per_table.extend(other.per_table);
    }
}

/// True iff the row at `(xmax, oldest_active)` is reclaimable. A
/// row is safely reclaimable when its delete is older than the
/// oldest snapshot still in flight (== no reader can still see
/// it).
///
/// `XMAX_ALIVE` (= 0) means "row not deleted" → always false.
#[inline]
#[must_use]
pub fn is_reclaimable(xmax: u64, oldest_active: u64) -> bool {
    xmax != XMAX_ALIVE && xmax < oldest_active
}

impl Table {
    /// Rebuild the hot rows for ascending, distinct positions from the vacuum
    /// horizon. Put all three vectors in the same order before rebuilding indexes.
    pub(crate) fn reclaim_hot_rows(&mut self, positions: &[usize]) -> usize {
        let mut to_reclaim = positions.iter().copied().peekable();
        let mut headers = PersistentVec::new();
        let mut rowids = PersistentVec::new();
        let mut removed_bytes = 0u64;
        let mut surviving_dead = 0;
        let old_len = self.rows.len();
        let rows = core::mem::take(&mut self.rows).into_retained(|position, row| {
            if to_reclaim.next_if_eq(&position).is_some() {
                removed_bytes =
                    removed_bytes.saturating_add(row_body_encoded_len(row, &self.schema) as u64);
                return false;
            }
            let header = self
                .headers
                .get(position)
                .copied()
                .unwrap_or_else(RowHeader::frozen);
            surviving_dead += u64::from(header.xmax != XMAX_ALIVE);
            headers.push_mut(header);
            let rowid = self
                .rowids
                .get(position)
                .copied()
                .unwrap_or_else(|| RowId(self.next_rowid.fetch_add(1, Ordering::Relaxed)));
            rowids.push_mut(rowid);
            true
        });

        debug_assert!(to_reclaim.next().is_none());
        debug_assert_eq!(rows.len() + positions.len(), old_len);
        debug_assert_eq!(rows.len(), headers.len());
        debug_assert_eq!(rows.len(), rowids.len());
        self.invalidate_expr_indices();
        self.rows = rows;
        self.headers = headers;
        self.rowids = rowids;
        self.hot_bytes = self.hot_bytes.saturating_sub(removed_bytes);
        self.dead_rows = surviving_dead;
        old_len - self.rows.len()
    }
}

impl crate::Catalog {
    /// v7.37.15 (Phase D) — fleet-wide vacuum pass. Walks every
    /// user table and reclaims rows whose delete-commit version is
    /// older than `oldest_active_snapshot`. Returns an aggregated
    /// report with per-table breakdown so hosts can emit metrics.
    ///
    /// `dry_run = true` reports the work without doing it. Use it
    /// to estimate the cost before scheduling a real pass.
    pub fn vacuum_all(&mut self, oldest_active_snapshot: u64, dry_run: bool) -> VacuumReport {
        let mut total = VacuumReport::default();
        // Snapshot the table names so we don't hold an immutable
        // borrow during the get_mut loop.
        let names: alloc::vec::Vec<alloc::string::String> = self
            .tables
            .iter()
            .map(|t| t.schema().name.clone())
            .collect();
        for name in names {
            let Some(t) = self.get_by_key_mut(&name) else {
                continue;
            };
            let r = t.vacuum(oldest_active_snapshot, dry_run);
            if r.rows_reclaimed > 0 {
                total.per_table.push((name, r.rows_reclaimed));
            }
            total.rows_reclaimed += r.rows_reclaimed;
            total.rows_examined += r.rows_examined;
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::row_header::XMAX_ALIVE;

    #[test]
    fn alive_row_is_not_reclaimable() {
        assert!(!is_reclaimable(XMAX_ALIVE, 100));
    }

    #[test]
    fn deleted_row_is_reclaimable_when_xmax_older_than_oldest_active() {
        assert!(is_reclaimable(10, 100));
    }

    #[test]
    fn deleted_row_is_not_reclaimable_while_snapshot_could_still_see_it() {
        // oldest_active = 5 means there's still a reader whose
        // snapshot was taken at version 5 (or earlier). That reader
        // could still observe the row even though it was deleted
        // at version 100. Don't reclaim.
        assert!(!is_reclaimable(100, 5));
    }

    #[test]
    fn report_merge_aggregates_counters() {
        let mut a = VacuumReport {
            rows_reclaimed: 5,
            rows_examined: 100,
            per_table: alloc::vec![("t".into(), 5)],
        };
        let b = VacuumReport {
            rows_reclaimed: 3,
            rows_examined: 40,
            per_table: alloc::vec![("u".into(), 3)],
        };
        a.merge(b);
        assert_eq!(a.rows_reclaimed, 8);
        assert_eq!(a.rows_examined, 140);
        assert_eq!(a.per_table.len(), 2);
    }
}
