//! The base table a materialized view is kept up to date from between
//! refreshes.

use alloc::string::String;

use crate::Engine;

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

    /// The key of a delta-maintainable view body's base table, the name
    /// its row changes carry: the written name reaches another database's
    /// or another schema's table of that name.
    pub(super) fn matview_base_key(&self, stmt: &spg_sql::ast::SelectStatement) -> Option<String> {
        matview_maintainable_base(stmt).map(|base| self.relation_key(&base))
    }

    /// The change count of each table a view body reads, by the key of the
    /// table the name reaches: writes are counted by that key, whatever
    /// search path or spelling named the table.
    pub(super) fn matview_dep_seqs(
        &self,
        deps: &alloc::collections::BTreeSet<String>,
    ) -> alloc::vec::Vec<(String, u64)> {
        let seqs = self.shared.table_change_seq.lock();
        deps.iter()
            .map(|t| {
                let key = self.relation_key(t);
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
        deps: &alloc::collections::BTreeSet<String>,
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
pub(super) fn matview_maintainable_base(stmt: &spg_sql::ast::SelectStatement) -> Option<String> {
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

pub(super) fn matview_dep_tables(
    stmt: &spg_sql::ast::SelectStatement,
) -> Option<alloc::collections::BTreeSet<String>> {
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
        out.insert(t.name.clone());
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
