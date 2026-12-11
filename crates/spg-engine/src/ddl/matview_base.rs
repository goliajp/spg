//! The base table a materialized view is kept up to date from between
//! refreshes.

use alloc::string::String;

use crate::{Engine, RowChange};

/// The row changes a transaction block made, held from the materialized views kept up to date
/// from them until it commits: a rolled-back write must never reach a view, and another
/// connection's REFRESH must not see one before it commits.
#[derive(Debug, Default, Clone)]
pub(crate) struct TxMatviewChanges {
    changes: alloc::vec::Vec<RowChange>,
    /// every base table of a view kept up to date that it wrote, also past the ceiling, by key
    tables: alloc::collections::BTreeSet<String>,
    /// the held changes are no longer the ones that commit (a ROLLBACK TO SAVEPOINT took some
    /// back, a REFRESH in the block already read some, or there were too many to hold): COMMIT
    /// sends the views over the written tables to a full refresh instead
    unsure: bool,
}

impl TxMatviewChanges {
    /// Hold the changes of the tables some view in `maintainable` is kept up to date from.
    fn hold(
        &mut self,
        drained: &[RowChange],
        maintainable: &alloc::collections::BTreeMap<String, String>,
    ) {
        // a statement's changes come table by table: each table is looked up once a run
        let mut run: Option<(&str, bool)> = None;
        for ch in drained {
            let t = ch.table_name();
            let is_base = match run {
                Some((name, is_base)) if name == t => is_base,
                _ => {
                    let is_base = maintainable.values().any(|base| base == t);
                    if is_base && !self.tables.contains(t) {
                        self.tables.insert(String::from(t));
                    }
                    run = Some((t, is_base));
                    is_base
                }
            };
            if !is_base || self.unsure {
                continue;
            }
            if self.changes.len() >= Engine::MATVIEW_DELTA_CEILING {
                self.unsure = true;
                self.changes = alloc::vec::Vec::new();
            } else {
                self.changes.push(ch.clone());
            }
        }
    }
}

impl Engine {
    /// v7.39 (round 736) — per-view buffered-delta ceiling. Past this, the view's next REFRESH
    /// is a full one (the buffer is the optimisation, not the truth).
    pub(crate) const MATVIEW_DELTA_CEILING: usize = 65_536;

    /// v7.39 (round 736) — fan the drained redo out to every
    /// maintainable view whose base table it touches.
    pub(crate) fn fan_out_matview_deltas(&mut self, drained: &[crate::RowChange]) {
        if self.world.matview_maintainable.is_empty() {
            return;
        }
        for ch in drained {
            let t = ch.table_name();
            let hit: alloc::vec::Vec<String> = self
                .world
                .matview_maintainable
                .iter()
                .filter(|(_, base)| *base == t)
                .map(|(mv, _)| mv.clone())
                .collect();
            for mv in hit {
                if self.world.matview_delta_overflow.contains(&mv) {
                    continue;
                }
                let buf = self.world.matview_delta_buf.entry(mv.clone()).or_default();
                if buf.len() >= Self::MATVIEW_DELTA_CEILING {
                    self.world.matview_delta_overflow.insert(mv.clone());
                    self.world.matview_delta_buf.remove(&mv);
                } else {
                    buf.push(ch.clone());
                    crate::MATVIEW_FANOUT_BUFFERED
                        .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }

    /// A statement's row changes: to the views at once outside a transaction block, held by the
    /// block until COMMIT inside one.
    pub(crate) fn route_matview_changes(&mut self, tx_id: crate::TxId, drained: &[RowChange]) {
        match self.tx_catalogs.get_mut(&tx_id) {
            Some(st) => st
                .matview_changes
                .hold(drained, &self.world.matview_maintainable),
            None => self.fan_out_matview_deltas(drained),
        }
    }

    /// The open block's held changes stop being the ones it will commit.
    pub(crate) fn matview_changes_unsure(&mut self) {
        if let Some(tx) = self.current_tx
            && let Some(st) = self.tx_catalogs.get_mut(&tx)
        {
            st.matview_changes.unsure = true;
        }
    }

    /// Whether COMMIT hands `tx`'s changes to a view kept up to date from a table it wrote,
    /// which writes the database: a split COMMIT ends next to readers, where it cannot.
    pub(crate) fn commit_reaches_a_matview(&self, tx: crate::TxId) -> bool {
        let Some(st) = self.tx_catalogs.get(&tx) else {
            return false;
        };
        (self.world.matview_maintainable.values()).any(|base| {
            st.matview_changes.tables.contains(base) || st.touched_tables.contains(base)
        })
    }

    /// COMMIT hands a block's held changes to the views. Every table it wrote (those it ran DML
    /// on, `dml_tables`, and the bases its changes reached) counts one more change, so a REFRESH
    /// run while the block was open, which read none of its rows, does not skip them next time.
    pub(crate) fn release_matview_changes(
        &mut self,
        held: TxMatviewChanges,
        dml_tables: &alloc::collections::BTreeSet<String>,
    ) {
        if self.world.catalog.materialized_views().is_empty() {
            return;
        }
        {
            let mut seqs = self.shared.table_change_seq.lock();
            for t in held.tables.union(dml_tables) {
                *seqs.entry(t.clone()).or_insert(0) += 1;
            }
        }
        if !held.unsure {
            self.fan_out_matview_deltas(&held.changes);
            return;
        }
        let views: alloc::vec::Vec<String> = (self.world.matview_maintainable.iter())
            .filter(|(_, base)| {
                held.tables.contains(base.as_str()) || dml_tables.contains(base.as_str())
            })
            .map(|(mv, _)| mv.clone())
            .collect();
        for mv in views {
            self.world.matview_delta_buf.remove(&mv);
            self.world.matview_delta_overflow.insert(mv);
        }
    }

    /// v7.39 (round 735, S14/B3) — record that `table`'s rows (or shape) changed. Cheap (one
    /// BTreeMap bump), called from every write entry; the materialized-view refresh watermark reads
    /// it.
    pub(crate) fn bump_table_change(&mut self, table: &str) {
        let k = self.relation_key(table);
        *self.shared.table_change_seq.lock().entry(k).or_insert(0) += 1;
    }

    /// `table` is about to be emptied wholesale (a TRUNCATE, or a REFRESH rewriting a view's
    /// backing table). A view over it sees the write at its next REFRESH, and refreshes through
    /// its body then: the row changes carry no removal of the rows emptied, so they are not a
    /// delta of it.
    pub(crate) fn table_emptied(&mut self, table: &str) {
        self.bump_table_change(table);
        // inside a block, the changes held for COMMIT carry no removal either
        self.matview_changes_unsure();
        let key = self.relation_key(table);
        let over: alloc::vec::Vec<String> = (self.world.matview_maintainable.iter())
            .filter(|(_, base)| **base == key)
            .map(|(mv, _)| mv.clone())
            .collect();
        for mv in over {
            self.world.matview_delta_buf.remove(&mv);
            self.world.matview_delta_overflow.insert(mv);
        }
    }

    /// After the relation keyed `old` was renamed or moved: a view of that
    /// name, or one counting or following writes to it, refreshes in full
    /// next time, which registers it again under the keys it reads now.
    /// Writes to the relation now carry its new key, and a relation made
    /// under the old name is another one.
    pub(super) fn retire_matviews_over(&mut self, old: &str) {
        let w = &self.world;
        let counted = |k: &String| {
            w.matview_refresh_watermark
                .get(k)
                .is_some_and(|marks| marks.iter().any(|(t, _)| t == old))
        };
        let views: alloc::vec::Vec<String> = (w.matview_refresh_watermark.keys())
            .chain(w.matview_maintainable.keys())
            .filter(|k| {
                k.as_str() == old
                    || w.matview_maintainable.get(*k).is_some_and(|b| b == old)
                    || counted(k)
            })
            .cloned()
            .collect();
        for v in views {
            self.retire_matview_maintenance(&v);
        }
    }

    /// The key of a delta-maintainable view body's base table, the name
    /// its row changes carry: the written name reaches another database's
    /// or another schema's table of that name.
    /// A view, a sequence or a catalog view is no base: its rows change
    /// without row changes of its own.
    pub(super) fn matview_base_key(&self, stmt: &spg_sql::ast::SelectStatement) -> Option<String> {
        let (base, qualified) = matview_maintainable_base(stmt)?;
        let key = self.matview_relation_key(&base, qualified);
        self.active_catalog().get_by_key(&key).map(|_| key)
    }

    /// The relations a view body reads, when each is a table whose writes
    /// are counted, so an unchanged count means unchanged rows: a view's,
    /// a sequence's or a catalog's rows change with no count of their own.
    pub(super) fn matview_counted_deps(
        &self,
        stmt: &spg_sql::ast::SelectStatement,
    ) -> Option<alloc::collections::BTreeSet<(String, bool)>> {
        let deps = matview_dep_tables(stmt)?;
        let cat = self.active_catalog();
        deps.iter()
            .all(|(t, q)| cat.get_by_key(&self.matview_relation_key(t, *q)).is_some())
            .then_some(deps)
    }

    /// The key of the relation a view body names: a body stored bound names
    /// its relations exactly, whatever the search path is now; text stored
    /// before bodies were bound walks the path.
    pub(super) fn matview_relation_key(&self, name: &str, qualified: bool) -> String {
        crate::qualify::stored_relation_key(self.active_catalog(), name, qualified)
            .unwrap_or_else(|| self.relation_key(name))
    }

    /// The change count of each table a view body reads, by the key of the
    /// table the name reaches: writes are counted by that key, whatever
    /// search path or spelling named the table.
    pub(super) fn matview_dep_seqs(
        &self,
        deps: &alloc::collections::BTreeSet<(String, bool)>,
    ) -> alloc::vec::Vec<(String, u64)> {
        let seqs = self.shared.table_change_seq.lock();
        deps.iter()
            .map(|(t, qualified)| {
                let key = self.matview_relation_key(t, *qualified);
                let n = seqs.get(key.as_str()).copied().unwrap_or(0);
                (key, n)
            })
            .collect()
    }

    /// The change counts a refresh of `name` compares with its last one. A
    /// view kept up to date between refreshes counts the base it is
    /// registered on, the key its buffered changes carry, so a REFRESH under
    /// another search path neither skips those changes nor counts another
    /// table.
    pub(super) fn matview_watermark(
        &self,
        name: &str,
        deps: &alloc::collections::BTreeSet<(String, bool)>,
    ) -> alloc::vec::Vec<(String, u64)> {
        match self.world.matview_maintainable.get(name) {
            Some(base) => {
                let n = self
                    .shared
                    .table_change_seq
                    .lock()
                    .get(base.as_str())
                    .copied()
                    .unwrap_or(0);
                alloc::vec![(base.clone(), n)]
            }
            None => self.matview_dep_seqs(deps),
        }
    }
}

/// v7.39 (round 737, S14/B3 knife 2) — the base table of a DELTA-MAINTAINABLE view body, or None.
/// Strictly narrower than `matview_dep_tables`: ONE stored table, pure projection items, a pure
/// WHERE, and none of the shapes whose delta is not row-local (aggregates / GROUP BY / DISTINCT
/// [ON] / ORDER / LIMIT / OFFSET / windows / SRFs — plus everything the dep collector already bails
/// on). Anything outside refreshes fully, as today.
pub(super) fn matview_maintainable_base(
    stmt: &spg_sql::ast::SelectStatement,
) -> Option<(String, bool)> {
    use spg_sql::ast::SelectItem;
    let deps = matview_dep_tables(stmt)?;
    // a self-join names its one table twice; a base row then yields many view rows, which a
    // row-by-row delta cannot follow
    if deps.len() != 1 || stmt.from.as_ref().is_some_and(|f| !f.joins.is_empty()) {
        return None;
    }
    if stmt.distinct
        || !stmt.distinct_on.is_empty()
        || stmt.group_by.is_some()
        || stmt.group_by_all
        || stmt.having.is_some()
        || !stmt.order_by.is_empty()
        || stmt.limit.is_some()
        || stmt.offset.is_some()
        || !stmt.window_check_exprs.is_empty()
        || crate::aggregate::uses_aggregate(stmt)
        || crate::window::select_has_window(stmt)
    {
        return None;
    }
    for item in &stmt.items {
        let SelectItem::Expr { expr, .. } = item else {
            return None;
        };
        if !crate::eval::fully_compilable(expr) || crate::select::expr_contains_builtin_srf(expr) {
            return None;
        }
    }
    if let Some(w) = &stmt.where_
        && !crate::eval::fully_compilable(w)
    {
        return None;
    }
    deps.into_iter().next()
}

/// The relations a view body reads, each as written with whether a schema
/// was written (or bound) with it.
pub(super) fn matview_dep_tables(
    stmt: &spg_sql::ast::SelectStatement,
) -> Option<alloc::collections::BTreeSet<(String, bool)>> {
    use spg_sql::ast::SelectItem;
    if !stmt.ctes.is_empty() || !stmt.unions.is_empty() {
        return None;
    }
    let from = stmt.from.as_ref()?;
    let mut out = alloc::collections::BTreeSet::new();
    let mut take = |t: &spg_sql::ast::TableRef| -> bool {
        if t.name.is_empty() || t.as_of_segment.is_some() || !t.names_a_relation() {
            return false;
        }
        out.insert((t.name.clone(), t.qualified));
        true
    };
    if !take(&from.primary) {
        return None;
    }
    for j in &from.joins {
        if !take(&j.table) {
            return None;
        }
        if j.on.as_ref().is_some_and(crate::expr_has_subquery) {
            return None;
        }
    }
    let any_sub = stmt.items.iter().any(|i| match i {
        SelectItem::Expr { expr, .. } => crate::expr_has_subquery(expr),
        _ => false,
    }) || stmt.where_.as_ref().is_some_and(crate::expr_has_subquery)
        || stmt
            .group_by
            .as_ref()
            .is_some_and(|gs| gs.iter().any(crate::expr_has_subquery))
        || stmt.having.as_ref().is_some_and(crate::expr_has_subquery)
        || stmt
            .order_by
            .iter()
            .any(|o| crate::expr_has_subquery(&o.expr));
    if any_sub {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::TxMatviewChanges;
    use crate::{Engine, RowChange};

    fn delete_in(table: &str) -> RowChange {
        RowChange::Delete {
            table: String::from(table),
            positions: alloc::vec![0],
            rowids: Vec::new(),
            writer_version: 0,
        }
    }

    #[test]
    fn a_block_holds_only_the_changes_of_a_views_base() {
        let maintainable = [(String::from("mv"), String::from("r"))].into();
        let mut held = TxMatviewChanges::default();
        let drained = ["x", "x", "r", "x"].map(delete_in);
        held.hold(&drained, &maintainable);
        assert_eq!(held.changes, alloc::vec![delete_in("r")]);
        assert_eq!(held.tables, [String::from("r")].into());
        // the writes of other tables count nothing towards the ceiling
        let many: Vec<RowChange> = (0..=Engine::MATVIEW_DELTA_CEILING)
            .map(|_| delete_in("x"))
            .collect();
        held.hold(&many, &maintainable);
        assert!(!held.unsure);
        assert_eq!(held.changes.len(), 1);
    }
}
