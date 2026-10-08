//! 9.2.0 (L1) — an in-place transaction's UPDATE, worked out next to
//! readers and written under a short latch.
//!
//! The statement runs in a read section up to its write: it finds its rows
//! under its snapshot, evaluates them, checks its constraints and takes its
//! row locks. Only the write latches the table, and the reader latches it
//! without leaving its section, so no write section — no DDL — can run
//! between what it read and what it writes. Under the latch it takes the
//! table as it is now (other transactions' row sections may have written it
//! since), confirms that every row it replaces is still the version it
//! read, writes the new versions under its writer version and puts the
//! table back.
//!
//! A row another writer replaced in between, or a write whose checks read
//! something another transaction could have changed since (a unique key,
//! a foreign key, an exclusion), goes back whole to a row section
//! ([`crate::EngineError::NeedsRowSection`]), which runs it the way every
//! write ran before.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_storage::row_header::{RowId, XMAX_ALIVE};
use spg_storage::{Row, Table, Value};

use crate::EngineError;

/// One row an UPDATE replaces: its position, the old values and the new.
pub(crate) type UpdatedRow = (usize, Vec<Value<'static>>, Vec<Value<'static>>);

impl crate::Engine {
    /// Do the checks an UPDATE of `table` made against its snapshot still
    /// hold when it writes later: none of the columns it changes is in a
    /// unique key, an exclusion constraint or a foreign key, on either
    /// side of it.
    pub(crate) fn update_checks_hold_later(&self, table: &Table, rows: &[UpdatedRow]) -> bool {
        let mut changed: Vec<usize> = Vec::new();
        for (_pos, old, new) in rows {
            for (i, (o, n)) in old.iter().zip(new.iter()).enumerate() {
                if o != n && !changed.contains(&i) {
                    changed.push(i);
                }
            }
        }
        if changed.is_empty() {
            return true;
        }
        let touches = |cols: &[usize]| cols.iter().any(|c| changed.contains(c));
        let schema = table.schema();
        if schema
            .uniqueness_constraints
            .iter()
            .any(|uc| touches(&uc.columns))
            || !schema.exclusion_constraints.is_empty()
            || schema
                .foreign_keys
                .iter()
                .any(|fk| touches(&fk.local_columns))
        {
            return false;
        }
        // An expression or partial unique index may read any column.
        if table.indices().iter().any(|idx| {
            idx.is_unique
                && (idx.expression.is_some()
                    || idx.partial_predicate.is_some()
                    || touches(&crate::constraints::unique_key_positions(idx)))
        }) {
            return false;
        }
        let name = &schema.name;
        !self.active_catalog().iter_tables().any(|child| {
            child
                .schema()
                .foreign_keys
                .iter()
                .any(|fk| fk.parent_table == *name && touches(&fk.parent_columns))
        })
    }

    /// Write `rows` into the table under catalog key `key`, as it is now,
    /// under writer version `v`. `Ok(None)` when a row is no longer the
    /// version this statement read: nothing was written, and the statement
    /// runs again in a row section. Otherwise the (old, new) row ids of
    /// each replacement, and where each new version was written.
    ///
    /// # Errors
    /// What writing a row version or its expression-index keys fails with;
    /// nothing is published then.
    pub(crate) fn write_update_latched(
        &mut self,
        key: &str,
        rows: &[UpdatedRow],
        v: u64,
        prune_horizon: u64,
        key_functions: Option<&spg_storage::Catalog>,
    ) -> Result<Option<Written>, EngineError> {
        let positions: Vec<usize> = rows.iter().map(|(pos, _, _)| *pos).collect();
        let Some(targets) = self.read_targets(key, &positions) else {
            return Ok(None);
        };
        self.write_latched(
            key,
            |cat: &spg_storage::Catalog, _: &spg_storage::snapshot::Snapshot, _: &()| {
                cat.get_by_key(key)
                    .is_some_and(|t| rows_unchanged(t, &targets))
            },
            (),
            |t: &mut Table, ()| write_rows(t, rows, v, prune_horizon, key_functions),
        )
    }

    /// What this statement read at `positions` of the table under `key`:
    /// each row's position, id and version, for [`rows_unchanged`] to
    /// confirm under the latch. `None` when a position is not there.
    pub(crate) fn read_targets(
        &self,
        key: &str,
        positions: &[usize],
    ) -> Option<Vec<(usize, RowId, u64)>> {
        let read = self.world.catalog.get_by_key(key)?;
        positions
            .iter()
            .map(|&pos| Some((pos, *read.rowids().get(pos)?, read.headers().get(pos)?.xmin)))
            .collect()
    }

    /// Latch the table under `key` from this read section and, if `check`
    /// holds on the database as it is now (under a snapshot taken now),
    /// run `write` on that table and put it back. `Ok(None)` — nothing
    /// written — when `check` fails or the table is gone. `data` goes to
    /// `check` by reference and to `write` by value.
    ///
    /// # Errors
    /// What `write` fails with; nothing is published then.
    pub(crate) fn write_latched<D, T>(
        &mut self,
        key: &str,
        check: impl FnOnce(&spg_storage::Catalog, &spg_storage::snapshot::Snapshot, &D) -> bool,
        data: D,
        write: impl FnOnce(&mut Table, D) -> Result<T, EngineError>,
    ) -> Result<Option<T>, EngineError> {
        let shared = Arc::clone(&self.shared);
        let mut latch = Latch::take(&shared.world, String::from(key));
        // After the latch: a writer that got in first is committed or in
        // progress in it.
        let live = self.check_snapshot();
        if latch.is_alone() {
            // The only one in: this reader's own view shares the world with
            // the one the latch took; let it go, so the table changes in
            // place instead of being copied for a reader that is not there.
            self.world = crate::world::WorldRef::Detached;
            let world = latch.world_mut();
            let written = if check(&world.catalog, &live, &data) {
                match world.catalog.get_by_key_mut(key) {
                    Some(t) => write(t, data).map(Some),
                    None => Ok(None),
                }
            } else {
                Ok(None)
            };
            if matches!(written, Ok(Some(_))) {
                world.commit_epoch = world.commit_epoch.wrapping_add(1);
            }
            self.world = crate::world::WorldRef::Shared(latch.give_back());
            return written;
        }
        if !check(&latch.shared_world().catalog, &live, &data) {
            return Ok(None);
        }
        let Some(mut table) = latch.shared_world().catalog.table_arc_by_key(key) else {
            return Ok(None);
        };
        let out = write(Arc::make_mut(&mut table), data)?;
        latch.publish(table);
        Ok(Some(out))
    }
}

/// Is each row this statement read still where and what it read? Rows are
/// only appended or stamped outside a write section, so a row keeps its
/// position unless vacuum moved it, which its id tells.
pub(crate) fn rows_unchanged(table: &Table, targets: &[(usize, RowId, u64)]) -> bool {
    targets.iter().all(|&(pos, rid, xmin)| {
        table.rowids().get(pos) == Some(&rid)
            && table
                .headers()
                .get(pos)
                .is_some_and(|h| h.xmin == xmin && h.xmax == XMAX_ALIVE)
    })
}

/// A table latched from a read section. Whatever happens after — the
/// write, an early return, an error, a panic — dropping it without
/// [`Latch::publish`] or [`Latch::give_back`] releases the latch, and
/// puts back a world it took, so no failure leaves the table latched or
/// the database gone.
struct Latch<'a> {
    lock: &'a crate::world::WorldLock,
    key: String,
    held: Option<crate::world::Latched>,
}

impl<'a> Latch<'a> {
    fn take(lock: &'a crate::world::WorldLock, key: String) -> Self {
        let held = lock.latch(core::slice::from_ref(&key));
        Self {
            lock,
            key,
            held: Some(held),
        }
    }

    fn is_alone(&self) -> bool {
        matches!(self.held, Some(crate::world::Latched::Alone(_)))
    }

    /// The world a shared latch sees: the version of the table to write
    /// is the one in it.
    fn shared_world(&self) -> &crate::world::World {
        match &self.held {
            Some(crate::world::Latched::Shared(w) | crate::world::Latched::Alone(w)) => w,
            None => unreachable!("a latch holds its world until it is consumed"),
        }
    }

    /// The world an alone latch took, to change in place. Unique once the
    /// reader has let its own view go; were another handle still on it,
    /// it is copied, which costs time and keeps that view intact.
    fn world_mut(&mut self) -> &mut crate::world::World {
        let Some(crate::world::Latched::Alone(arc)) = &mut self.held else {
            unreachable!("only an alone latch is changed in place");
        };
        if Arc::get_mut(arc).is_none() {
            *arc = Arc::new((**arc).clone());
        }
        Arc::get_mut(arc).expect("just made unique")
    }

    /// Put back the world an alone latch took; the reader's view from now.
    fn give_back(mut self) -> Arc<crate::world::World> {
        let Some(crate::world::Latched::Alone(world)) = self.held.take() else {
            unreachable!("only an alone latch took the world");
        };
        self.lock
            .end_latched_alone(world.clone(), core::slice::from_ref(&self.key));
        world
    }

    fn publish(mut self, table: Arc<Table>) {
        if self.held.take().is_some() {
            self.lock
                .publish_latched(&[(core::mem::take(&mut self.key), table)]);
        }
    }
}

impl Drop for Latch<'_> {
    fn drop(&mut self) {
        let keys = core::slice::from_ref(&self.key);
        match self.held.take() {
            Some(crate::world::Latched::Alone(world)) => self.lock.end_latched_alone(world, keys),
            Some(crate::world::Latched::Shared(_)) => self.lock.unlatch(keys),
            None => {}
        }
    }
}

/// Replace each row with its new version: the old one's `xmax` and the new
/// one's `xmin` are `v`. Then refill any expression index the writes
/// retired, as the statement's end does for a write section.
fn write_rows(
    table: &mut Table,
    rows: &[UpdatedRow],
    v: u64,
    prune_horizon: u64,
    key_functions: Option<&spg_storage::Catalog>,
) -> Result<Written, EngineError> {
    table.set_prune_horizon(prune_horizon);
    let expr_plan = crate::expr_index::ExprKeyPlan::for_table(table)?;
    let columns = expr_plan.as_ref().map(|_| table.schema_shared());
    let (mut pairs, mut versions) = (Vec::new(), Vec::new());
    for (pos, _old, new) in rows {
        let old_rid = table.rowids().get(*pos).copied();
        table
            .mark_row_deleted(*pos, v)
            .map_err(EngineError::Storage)?;
        let keys = match (&expr_plan, &columns) {
            (Some(plan), Some(cols)) => Some(plan.row_keys(&cols.columns, new, key_functions)?),
            _ => None,
        };
        table
            .insert_with_xmin_keyed(Row::new(new.clone()), v, keys.as_deref())
            .map_err(EngineError::Storage)?;
        versions.push(crate::dml::returning::Version::last(table));
        if let (Some(o), Some(&n)) = (old_rid, table.rowids().get(table.rowids().len() - 1)) {
            pairs.push((o, n));
        }
    }
    if !table.stale_expression_indices().is_empty() || !table.stale_collated_indices().is_empty() {
        crate::expr_index::refresh(table, key_functions)?;
    }
    Ok((pairs, versions))
}

type Written = (Vec<(RowId, RowId)>, Vec<crate::dml::returning::Version>);
