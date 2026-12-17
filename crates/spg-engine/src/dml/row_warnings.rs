//! What the assignments of a MySQL session's UPDATE warn of, by row. MySQL
//! 9.7 assigns, checks and writes one row before it takes up the next, so
//! SHOW WARNINGS lists them row by row, and after a statement that failed
//! those of the rows up to the one that failed it.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Value};

use super::{Engine, ViewCheck};
use crate::constraints::{self, ParentKeyView};
use crate::{EngineError, MysqlWarning, enforce_check_constraints, mysql_truncation};

/// Dropped before [`Self::all`] took them, the statement has failed: they
/// are left for its diagnostics.
#[derive(Default)]
pub(crate) struct RowWarnings {
    /// each with the position of its row
    list: Vec<(usize, MysqlWarning)>,
    /// the rows in the order the statement takes them, when an ORDER BY says
    pub(super) order: Option<Vec<usize>>,
    /// the row that failed the statement, were it to fail now
    pub(super) at: Option<usize>,
}

impl RowWarnings {
    pub(super) fn extend(&mut self, pos: usize, warnings: Vec<MysqlWarning>) {
        self.list.extend(warnings.into_iter().map(|w| (pos, w)));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Only those of the rows of `planned`, which is in position order.
    pub(super) fn keep(&mut self, planned: &[(usize, Vec<Value<'static>>)]) {
        let kept = |p: &usize| planned.binary_search_by_key(p, |(q, _)| *q).is_ok();
        self.list.retain(|(p, _)| kept(p));
    }

    fn up_to(&mut self, last: Option<usize>) -> Vec<MysqlWarning> {
        let mut list = core::mem::take(&mut self.list);
        if list.is_empty() {
            return Vec::new();
        }
        let turns: Option<hashbrown::HashMap<usize, usize>> = (self.order.as_ref()).map(|o| {
            o.iter()
                .enumerate()
                .map(|(turn, pos)| (*pos, turn))
                .collect()
        });
        let turn = |pos: usize| match &turns {
            Some(t) => t.get(&pos).copied().unwrap_or(usize::MAX),
            None => pos,
        };
        if let Some(last) = last {
            list.retain(|(p, _)| turn(*p) <= turn(last));
        }
        list.sort_by_key(|(p, _)| turn(*p));
        list.into_iter().map(|(_, w)| w).collect()
    }

    /// Those of a statement that has passed its checks.
    pub(super) fn all(mut self) -> Vec<MysqlWarning> {
        self.up_to(None)
    }
}

impl Drop for RowWarnings {
    fn drop(&mut self) {
        let mut left = self.up_to(self.at);
        // ahead of what the expressions and the checks warned of, as `all` is
        left.append(&mut mysql_truncation::take_warned());
        mysql_truncation::append_assignment_conditions(&mut left);
    }
}

impl Engine {
    /// The first row of `planned`, in the order MySQL takes them, that one
    /// of `check_update_plan`'s checks refuses.
    pub(super) fn first_refused_row(
        &mut self,
        (table, qualified): (&str, bool),
        cols: &[ColumnSchema],
        planned: &[(usize, Vec<Value<'static>>)],
        sess: &crate::eval::DmlSession,
        view_check: Option<&ViewCheck>,
        order: Option<&[usize]>,
    ) -> Option<usize> {
        let key = self.target_key(table, qualified);
        let t = self.active_catalog().get_by_key(&key)?;
        let fks = t.schema().foreign_keys.clone();
        let old: hashbrown::HashMap<usize, Vec<Value<'static>>> = (planned.iter())
            .map(|(p, _)| (*p, t.rows()[*p].values.clone()))
            .collect();
        let moved = |p: usize, new: &[Value<'static>], c: usize| old[&p].get(c) != new.get(c);
        let changed = (planned.iter())
            .flat_map(|(p, new)| (0..new.len()).filter(|&c| moved(*p, new, c)))
            .collect();
        let deferred = self.uniques_deferred_now(table);
        let fks = self.firing_checks(table, fks, 1);
        let fks = self.immediate_fks(&fks);
        let (cat, live) = (self.active_catalog(), self.check_snapshot());
        let planned = crate::mysql_ignore::in_order(planned, order);
        let duplicate = core::cell::Cell::new(None);
        let _ = constraints::enforce_unique_updates(
            cat,
            &key,
            &planned,
            &changed,
            &deferred,
            true,
            &live,
            Some(&duplicate),
        );
        let refused = |(pos, new): &(usize, Vec<Value<'static>>)| -> Result<(), EngineError> {
            let one = core::slice::from_ref(new);
            enforce_check_constraints(self, &key, one, Some(sess))?;
            if let Some(check) = view_check {
                self.enforce_view_check(check, one, cols, table)?;
            }
            for fk in &fks {
                if fk.local_columns.iter().any(|&c| moved(*pos, new, c)) {
                    let fk = core::slice::from_ref(fk);
                    let _found = constraints::enforce_fk_inserts(cat, table, fk, one, true, &live)?;
                }
            }
            let plan = [(*pos, old[pos].clone(), new.clone())];
            let (snapshot, fires) = ((&live, ParentKeyView::Planned), |s| self.fires_now(s));
            constraints::plan_fk_parent_updates(cat, table, &plan, snapshot, &fires).map(|_| ())
        };
        crate::mysql_div_zero::quietly(|| {
            (planned.iter())
                .find(|row| duplicate.get() == Some(row.0) || refused(row).is_err())
                .map(|(pos, _)| *pos)
        })
    }
}
