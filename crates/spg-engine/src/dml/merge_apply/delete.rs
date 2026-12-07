//! Applying MERGE's DELETE runs and tracking rows after physical removal.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use spg_storage::Row;

use super::super::not_updated_concurrently;
use super::super::returning;
use super::{Applied, MergeAct, MergeFired, MergeRetRecord, MergeTarget};
use crate::{CancelToken, Engine, EngineError};

impl Engine {
    pub(super) fn merge_deletes(
        &mut self,
        t: &MergeTarget<'_>,
        seg: &mut [MergeAct],
        later: &mut [MergeAct],
        ret: &mut [MergeRetRecord],
        st: &mut Applied,
        (xmin, cancel): (u64, CancelToken<'_>),
    ) -> Result<(), EngineError> {
        let mut kept: Vec<(usize, Row<'static>, Option<usize>)> = Vec::new();
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for act in seg.iter() {
            let MergeAct::Delete { pos, ret: slot } = act else {
                continue;
            };
            let fires = !st.before_delete.is_empty();
            let old = self.merge_target_row(t.name, *pos, (xmin, fires))?;
            let fired = self.merge_before(
                t,
                (&st.before_delete, "DELETE"),
                (None, &old),
                st.cfg.as_deref(),
                (&mut deferred, &mut notices),
            )?;
            if fired.is_some() || st.before_delete.is_empty() {
                kept.push((*pos, old, *slot));
            }
        }
        let positions: Vec<usize> = kept.iter().map(|(p, ..)| *p).collect();
        self.note_merge_rows(t.name, &[], &positions);
        self.count_writes(t.name, 0, 0, positions.len());
        let inplace = self.mvcc_inplace();
        let prune_horizon = self.version_prune_horizon();
        let table = self.merge_table_mut(t.name)?;
        table.set_prune_horizon(prune_horizon);
        for (pos, _, slot) in &kept {
            if let Some(s) = slot {
                ret[*s].old_version = Some((returning::Version::at(table, *pos), xmin));
            }
        }
        if inplace {
            // tombstoned, as a DELETE's rows are: removed outright, they would
            // leave the snapshot of every reader sharing the committed tables
            for &idx in &positions {
                not_updated_concurrently(table, idx, xmin)?;
                let _ = table.mark_row_deleted(idx, xmin);
            }
        } else if !positions.is_empty() {
            table.delete_rows(&positions);
            shift_after_delete(&positions, later, ret, st);
        }
        st.stats.deleted += kept.len();
        st.gone
            .extend(kept.iter().map(|(_, r, _)| r.values.clone()));
        if st.after_delete {
            st.fired
                .extend(kept.into_iter().map(|(_, old, _)| MergeFired::Delete(old)));
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)
    }
}

/// Positions after a removed row change on the copied write path.
fn shift_after_delete(
    positions: &[usize],
    later: &mut [MergeAct],
    ret: &mut [MergeRetRecord],
    st: &mut Applied,
) {
    let gone: BTreeSet<usize> = positions.iter().copied().collect();
    let shift = |p: &mut usize| *p -= gone.range(..*p).count();
    later
        .iter_mut()
        .filter_map(MergeAct::pos_mut)
        .for_each(shift);
    let unread = ret.iter_mut().filter(|r| r.old_version.is_none());
    unread.filter_map(|r| r.old_pos.as_mut()).for_each(shift);
    if let Some(updates) = &mut st.at_end {
        updates.iter_mut().for_each(|(pos, ..)| shift(pos));
    }
}
