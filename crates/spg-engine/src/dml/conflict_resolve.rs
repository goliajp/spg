//! `ON CONFLICT`: which incoming rows go in, which turn into an update of
//! the row they collide with, and which are dropped.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use spg_storage::{Row, Value};

pub(crate) mod conflict_names;

use super::insert_placed::RowPlaces;
use super::{auto_renumber, conflict_update, returning};
use crate::{Engine, EngineError, lookup_row_position_by_keys};

/// 21000, as PG words it.
pub(super) const AFFECTED_TWICE: &str = "ON CONFLICT DO UPDATE command cannot affect row a \
     second time\nHINT:  Ensure that no rows proposed for insertion within the same command \
     have duplicate constrained values.";

type Resolved = (
    Vec<Vec<Value<'static>>>,
    // (target_pos, new_row, old_row) — the pre-update row is the OLD
    // image for `RETURNING OLD.*` on the DO UPDATE path (v7.39 r129).
    Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>,
    // the rows kept before each of those, by its target_pos
    BTreeMap<usize, usize>,
    usize,
    Vec<crate::MysqlWarning>,
);

impl Engine {
    /// (ON CONFLICT) Resolve a `DO NOTHING` / `DO UPDATE` clause against
    /// the post-parse row set: drop or reroute conflicting rows, queue
    /// updates for the existing rows they collide with, and return the
    /// rows that survive to be inserted plus those queued updates.
    pub(super) fn resolve_insert_on_conflict(
        &self,
        table_name: &str,
        // what the statement knows the table as
        target: &str,
        // the clause, where the rows stand in the statement, and its IGNORE
        (clause, placed): (&spg_sql::ast::OnConflictClause, (RowPlaces<'_>, bool)),
        all_values: Vec<Vec<Value<'static>>>,
        renumber: Option<&mut auto_renumber::AutoRenumber>,
    ) -> Result<Resolved, EngineError> {
        let rows = (table_name, target, clause);
        self.resolve_on_conflict_from(rows, all_values, renumber, (usize::MAX, placed))
    }

    /// As `resolve_insert_on_conflict`, where the rows at or past
    /// `ours_from` are ones the statement itself wrote.
    pub(super) fn resolve_on_conflict_from(
        &self,
        (table_name, target, clause): (&str, &str, &spg_sql::ast::OnConflictClause),
        all_values: Vec<Vec<Value<'static>>>,
        mut renumber: Option<&mut auto_renumber::AutoRenumber>,
        (ours_from, (places, ignore)): (usize, (RowPlaces<'_>, bool)),
    ) -> Result<Resolved, EngineError> {
        // a zero date the SET gives is warned of, not refused
        let bend = !self.sess().mysql_strict || ignore;
        let mut pending_updates: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)> =
            Vec::new();
        let (mut skipped_count, mut turns) = (0usize, BTreeMap::new());
        let mut warnings = Vec::new();
        let mut update: Option<conflict_update::ConflictUpdate> = None;
        // `ON CONFLICT ON CONSTRAINT <name>` is that constraint's columns,
        // named as pg_constraint names it
        let named_columns: Option<Vec<usize>> = if let Some(cname) = &clause.constraint_name {
            let table = self
                .active_catalog()
                .get_by_key(table_name)
                .ok_or_else(|| spg_storage::StorageError::TableNotFound {
                    name: alloc::string::String::from(table_name),
                })?;
            let schema = table.schema();
            let found = schema.uniqueness_constraints.iter().find(|uc| {
                crate::system_catalog::pg_unique_conname(table, uc, table_name)
                    .eq_ignore_ascii_case(cname)
            });
            let found = found.ok_or_else(|| conflict_names::missing_constraint(cname, table_name));
            Some(found?.columns.clone())
        } else {
            None
        };
        // a logged statement's WHERE was not looked at by older releases
        if !clause.mysql_lowered
            && !crate::replay_mode::active()
            && let Some(t) = self.active_catalog().get_by_key(table_name)
        {
            conflict_names::refuse_missing_columns(t.schema(), target, clause)?;
        }
        let unqualified = conflict_names::unqualified(clause, target, table_name);
        let clause = unqualified.as_ref().unwrap_or(clause);
        // v7.39 (round 240) — DO UPDATE has one row to find, so PG requires
        // an explicit conflict target for it (42601).
        if clause.target.is_empty()
            && named_columns.is_none()
            && !clause.mysql_lowered
            && matches!(clause.action, spg_sql::ast::OnConflictAction::Update { .. })
        {
            return Err(EngineError::Unsupported(
                "ON CONFLICT DO UPDATE requires inference specification or constraint name".into(),
            ));
        }
        let catalog = self.active_catalog();
        let mysql_ignore = self.sess().speaks_mysql
            && clause.mysql_lowered
            && matches!(clause.action, spg_sql::ast::OnConflictAction::Nothing);
        let arbiters = crate::constraints::on_conflict_arbiters(
            catalog,
            table_name,
            &clause.target,
            clause.index_where.as_ref(),
            named_columns,
            mysql_ignore,
        )?;
        let table = catalog.get_by_key(table_name).ok_or_else(|| {
            spg_storage::StorageError::TableNotFound {
                name: alloc::string::String::from(table_name),
            }
        })?;
        crate::arbiter_deferrable::refuse(table, &arbiters, all_values.len())?;
        let mysql = self.in_mysql_dialect();
        let mysql_arbiter = mysql && clause.mysql_lowered;
        let live = self.check_snapshot();
        // 9.0.0 — an expression-index arbiter reads its key through the
        // uniqueness check's own keyer, parsed once per statement.
        let mut keyers = Vec::with_capacity(arbiters.len());
        for a in &arbiters {
            keyers.push(match &a.key {
                crate::constraints::ArbiterKey::Index(name) => {
                    let idx = table
                        .indices()
                        .iter()
                        .find(|i| &i.name == name)
                        .ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!(
                                "ON CONFLICT arbiter index {name:?} disappeared"
                            ))
                        })?;
                    Some((
                        idx,
                        crate::constraints::UniqueIndexKeyer::new(idx, table.schema(), mysql)?
                            .calling(Some(catalog)),
                    ))
                }
                crate::constraints::ArbiterKey::Columns(_) => None,
            });
        }
        let key_of =
            |ai: usize, values: &[Value<'static>]| -> Result<Vec<Value<'static>>, EngineError> {
                match (&arbiters[ai].key, &keyers[ai]) {
                    (crate::constraints::ArbiterKey::Columns(cols), _) if mysql_arbiter => Ok(
                        crate::constraints::mysql_conflict_key(catalog, table, cols, values),
                    ),
                    (crate::constraints::ArbiterKey::Columns(cols), _) => Ok(
                        crate::constraints::conflict_key(catalog, table, cols, values),
                    ),
                    (crate::constraints::ArbiterKey::Index(_), Some((_, keyer))) => {
                        keyer.key_of(values)
                    }
                    (crate::constraints::ArbiterKey::Index(name), None) => {
                        Err(EngineError::Unsupported(alloc::format!(
                            "ON CONFLICT arbiter index {name:?} has no keyer"
                        )))
                    }
                }
            };
        // Is the incoming row in arbiter `ai`'s index at all?
        let in_index = |ai: usize, values: &[Value<'static>]| -> Result<bool, EngineError> {
            if let Some((_, keyer)) = &keyers[ai] {
                return keyer.participates(values);
            }
            Ok(match &arbiters[ai].predicate {
                Some(pred) => crate::constraints::row_satisfies_index_predicate(
                    catalog,
                    table_name,
                    pred,
                    &Row::new(values.to_vec()),
                ),
                None => true,
            })
        };
        let mut kept: Vec<Vec<Value<'static>>> = Vec::with_capacity(all_values.len());
        // Per-arbiter batch-local keys (a bare clause tracks several sets).
        let mut seen_keys: Vec<Vec<Vec<Value<'static>>>> = alloc::vec![Vec::new(); arbiters.len()];
        for (r, mut values) in all_values.into_iter().enumerate() {
            if let Some(rn) = &renumber {
                rn.assign(r, &mut values);
            }
            // SQL spec: NULL in any conflict key part means "no conflict
            // possible" — UNLESS the constraint says NULLS NOT DISTINCT.
            let mut collides_with_table = false;
            let mut collides_with_batch = false;
            // Which arbiter hit, and the row it hit — the DO UPDATE row
            // lookup keys off it (a bare clause can have several).
            let mut hit_arbiter = 0usize;
            let mut hit_row: Option<usize> = None;
            let mut keys: Vec<Option<Vec<Value<'static>>>> = Vec::with_capacity(arbiters.len());
            for (ai, arbiter) in arbiters.iter().enumerate() {
                let kt = key_of(ai, &values)?;
                if (!arbiter.nnd && kt.iter().any(|v| matches!(v, Value::Null)))
                    || !in_index(ai, &values)?
                {
                    keys.push(None);
                    continue;
                }
                let first_hit = !collides_with_table && !collides_with_batch;
                match (&arbiter.key, &keyers[ai]) {
                    (crate::constraints::ArbiterKey::Columns(cols), _) if mysql_arbiter => {
                        match crate::constraints::mysql_column_arbiter_hit(
                            catalog,
                            table,
                            (cols, arbiter.predicate.as_deref()),
                            (&values, &kt),
                            &live,
                        ) {
                            crate::constraints::ArbiterHit::None => {}
                            hit => {
                                if first_hit {
                                    hit_arbiter = ai;
                                    if let crate::constraints::ArbiterHit::Hot(r) = hit {
                                        hit_row = Some(r);
                                    }
                                }
                                collides_with_table = true;
                            }
                        }
                    }
                    (crate::constraints::ArbiterKey::Columns(cols), _) => {
                        let refs: Vec<&Value> = kt.iter().collect();
                        if crate::constraints::on_conflict_keys_exist_where(
                            catalog,
                            table_name,
                            cols,
                            &refs,
                            arbiter.predicate.as_deref(),
                            &self.check_snapshot(),
                        ) {
                            if first_hit {
                                hit_arbiter = ai;
                            }
                            collides_with_table = true;
                        }
                    }
                    (crate::constraints::ArbiterKey::Index(_), Some((idx, keyer))) => {
                        match crate::constraints::index_arbiter_hit(
                            catalog,
                            table,
                            idx,
                            keyer,
                            &kt,
                            mysql,
                            &self.check_snapshot(),
                        )? {
                            crate::constraints::ArbiterHit::None => {}
                            hit => {
                                if first_hit {
                                    hit_arbiter = ai;
                                    if let crate::constraints::ArbiterHit::Hot(r) = hit {
                                        hit_row = Some(r);
                                    }
                                }
                                collides_with_table = true;
                            }
                        }
                    }
                    (crate::constraints::ArbiterKey::Index(_), None) => {}
                }
                if seen_keys[ai]
                    .iter()
                    .any(|k| crate::constraints::same_key(k, &kt))
                {
                    if !collides_with_table && !collides_with_batch {
                        hit_arbiter = ai;
                    }
                    collides_with_batch = true;
                }
                keys.push(Some(kt));
            }
            let collides = collides_with_table || collides_with_batch;
            match (&clause.action, collides) {
                (_, false) => {
                    for (ai, key) in keys.into_iter().enumerate() {
                        if let Some(kt) = key {
                            seen_keys[ai].push(kt);
                        }
                    }
                    if let Some(rn) = renumber.as_deref_mut() {
                        rn.keep(r, &values);
                    }
                    kept.push(values);
                }
                (spg_sql::ast::OnConflictAction::Nothing, true) => {
                    skipped_count += 1;
                    if mysql_ignore {
                        warnings.push(arbiters[hit_arbiter].mysql_duplicate_warning(
                            table,
                            &values,
                            keyers[hit_arbiter].as_ref().map(|(_, keyer)| keyer),
                        )?);
                    }
                }
                (
                    spg_sql::ast::OnConflictAction::Update {
                        assignments,
                        where_,
                    },
                    true,
                ) => {
                    // v7.38 (read01 sweep) — PG refuses to touch a row twice in
                    // one command (21000).
                    if collides_with_batch {
                        return Err(EngineError::Unsupported(AFFECTED_TWICE.into()));
                    }
                    let key_tuple_owned = key_of(hit_arbiter, &values)?;
                    let target_pos = match (&arbiters[hit_arbiter].key, hit_row) {
                        (_, Some(r)) => Some(r),
                        (crate::constraints::ArbiterKey::Index(_), None) => None,
                        (crate::constraints::ArbiterKey::Columns(_), None) if mysql_arbiter => None,
                        (crate::constraints::ArbiterKey::Columns(cols), None) => {
                            let refs: Vec<&Value> = key_tuple_owned.iter().collect();
                            lookup_row_position_by_keys(
                                catalog,
                                table_name,
                                cols,
                                &refs,
                                &self.check_snapshot(),
                            )
                        }
                    }
                    .ok_or_else(|| {
                        EngineError::Unsupported(
                            "ON CONFLICT DO UPDATE: conflict detected but row \
                                 position could not be resolved (cold-tier row?)"
                                .into(),
                        )
                    })?;
                    // a row the statement wrote is never updated again, and
                    // PG says so before it weighs the WHERE or the SET
                    if target_pos >= ours_from {
                        return Err(EngineError::Unsupported(AFFECTED_TWICE.into()));
                    }
                    // Claim this key so a later duplicate in the same batch is
                    // caught above, on the arbiter that produced the hit.
                    seen_keys[hit_arbiter].push(key_tuple_owned);
                    // Snapshot the pre-update row: PG's `RETURNING OLD.*` on a
                    // DO UPDATE returns the conflicting row as it was BEFORE the update applied.
                    let old_row_vals: Vec<Value<'static>> = table
                        .rows()
                        .get(target_pos)
                        .map(|r| r.values.clone())
                        .unwrap_or_default();
                    let update = match &update {
                        Some(u) => u,
                        None => update.insert(conflict_update::ConflictUpdate::new(
                            self,
                            (table_name, target),
                            assignments,
                            where_.as_ref(),
                        )?),
                    };
                    let updated = update.apply(
                        self,
                        (&old_row_vals, returning::Version::at(table, target_pos)),
                        &values,
                        (places.nth(r), bend, &mut warnings),
                    )?;
                    if let Some(new_row) = updated {
                        if let Some(rn) = renumber.as_deref_mut() {
                            rn.updates(r, &values, &old_row_vals);
                        }
                        turns.insert(target_pos, kept.len());
                        pending_updates.push((target_pos, new_row, old_row_vals));
                    } else {
                        skipped_count += 1;
                    }
                }
            }
        }
        Ok((kept, pending_updates, turns, skipped_count, warnings))
    }
}
