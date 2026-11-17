//! Whether an index probe found a row the statement can see.

use spg_storage::posting::PostingList;
use spg_storage::snapshot::Snapshot;
use spg_storage::{Index, IndexKey, RowLocator, Table};

use crate::Engine;

impl Engine {
    /// Does any row behind `locators` exist for this statement? A deleted
    /// row keeps its key in the index until vacuum, and a row another
    /// transaction has not committed is there too, so finding the key is
    /// not the answer: `count(*) … WHERE pk = outer.col` read 1 for a row
    /// deleted a statement earlier. `snapshot` is taken on first need and
    /// kept for the caller's next probe.
    pub(crate) fn probe_sees(
        &self,
        table: &Table,
        locators: &PostingList,
        snapshot: &mut Option<Snapshot>,
    ) -> bool {
        locators.iter().any(|loc| match *loc {
            RowLocator::Hot(i) => {
                // a frozen live row is visible to every snapshot; SKIP
                // LOCKED is the one exclusion that still needs asking
                let all_visible = self.lock_skip_rows.is_empty()
                    && table
                        .headers()
                        .get(i)
                        .is_some_and(|h| h.is_all_visible_fast());
                all_visible
                    || table
                        .is_row_visible(i, snapshot.get_or_insert_with(|| self.current_snapshot()))
            }
            RowLocator::Cold { .. } => true,
        })
    }

    /// One primary-key probe, counted as one scan of `idx`.
    pub(super) fn pk_probe_sees(&self, table: &Table, idx: &Index, key: &IndexKey) -> bool {
        let seen = self.probe_sees(table, idx.lookup_eq(key), &mut None);
        table.note_index_scan(idx, u64::from(seen));
        seen
    }
}
