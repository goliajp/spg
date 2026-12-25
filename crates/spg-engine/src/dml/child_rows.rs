//! The writes a foreign key's action makes in a child table, stamped with
//! the statement's version as the statement's own writes are.
//!
//! They used to change the child's rows in place and remove them outright,
//! so a transaction working on a copy of the database had no record of them:
//! when another had committed to the child meanwhile, COMMIT took its rows
//! and dropped the action's, and the children of a deleted parent stayed.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Row, StorageError, Table, Value};

use crate::locks::LockMode;
use crate::{Engine, EngineError};

/// The rows one statement's actions rewrote, by table and the position each
/// had before.
#[derive(Debug, Default)]
pub(crate) struct Moved {
    /// where each went
    to: BTreeMap<String, BTreeMap<usize, usize>>,
    /// the columns an action set there
    set: BTreeMap<String, BTreeMap<usize, Vec<usize>>>,
}

impl Moved {
    /// Put each of `at`, positions of `target`'s rows, where its row is now.
    pub(super) fn follow<'a>(
        &self,
        e: &Engine,
        target: &str,
        at: impl Iterator<Item = &'a mut usize>,
    ) {
        if let Some(t) = e.active_catalog().get(target) {
            for pos in at {
                *pos = self.now(&t.schema().name, *pos);
            }
        }
    }

    /// The newest version of the row that was at `pos` of `table`.
    pub(crate) fn now(&self, table: &str, mut pos: usize) -> usize {
        while let Some(&next) = self.to.get(table).and_then(|m| m.get(&pos)) {
            pos = next;
        }
        pos
    }

    /// `action` is about to write these cells of `table`.
    pub(super) fn note_set(&mut self, table: &str, positions: &[usize], columns: &[usize]) {
        for (&pos, &col) in positions.iter().zip(columns) {
            let at = self.now(table, pos);
            let rows = self.set.entry(String::from(table)).or_default();
            rows.entry(at).or_default().push(col);
        }
    }

    /// The columns actions set in the row that was at `pos` of `table`.
    fn set_on_the_way(&self, table: &str, mut pos: usize) -> Vec<usize> {
        let mut set = Vec::new();
        while let Some(&next) = self.to.get(table).and_then(|m| m.get(&pos)) {
            set.extend(
                self.set
                    .get(table)
                    .and_then(|m| m.get(&pos))
                    .into_iter()
                    .flatten(),
            );
            pos = next;
        }
        set
    }

    /// An UPDATE's own rows that its actions rewrote too (keys that refer to
    /// each other in a cycle): the version it goes on from, and the columns
    /// the actions set.
    pub(super) fn carry_into(
        &self,
        table: &Table,
        rows: &mut [(usize, Vec<Value<'static>>)],
        plan: &mut [(usize, Vec<Value<'static>>, Vec<Value<'static>>)],
    ) {
        if !self.to.contains_key(&table.schema().name) {
            return;
        }
        for ((pos, row), (plan_pos, old, new)) in rows.iter_mut().zip(plan) {
            let at = self.now(&table.schema().name, *pos);
            if at == *pos {
                continue;
            }
            let set = self.set_on_the_way(&table.schema().name, *pos);
            for (c, v) in table.rows()[at].values.iter().enumerate() {
                if set.contains(&c) || old.get(c) != Some(v) {
                    row[c] = v.clone();
                    new[c] = v.clone();
                }
            }
            old.clone_from(&table.rows()[at].values);
            (*pos, *plan_pos) = (at, at);
        }
    }
}

impl Engine {
    /// Write `rows` of the table keyed `table`, each its position, its old values and its new
    /// ones (none: deleted), after locking them as a statement naming them
    /// would; where each stands then.
    pub(super) fn write_child_rows(
        &mut self,
        table: &str,
        rows: &[(usize, Row<'static>, Option<Row<'static>>)],
        moved: &mut Moved,
    ) -> Result<Vec<usize>, EngineError> {
        let inplace = self.mvcc_inplace();
        let v = self.writer_version_for_current_stmt();
        self.child_rows_in_snapshot(table, rows)?;
        self.lock_child_rows(table, rows, v)?;
        let cat = self.active_catalog();
        let named = crate::bind_names::exact_name(cat, table);
        let functions = crate::expr_index::function_scope(cat, &named);
        let horizon = self.version_prune_horizon();
        let missing = || {
            EngineError::Storage(StorageError::TableNotFound {
                name: String::from(table),
            })
        };
        let t = self
            .active_catalog_mut()
            .get_by_key_mut(table)
            .ok_or_else(missing)?;
        if !inplace {
            let gone: Vec<usize> = (rows.iter())
                .filter_map(|(p, _, new)| new.is_none().then_some(*p))
                .collect();
            for (pos, _, new) in rows {
                if let Some(new) = new {
                    t.update_row(*pos, new.values.clone())?;
                }
            }
            t.delete_rows(&gone);
            return Ok(rows.iter().map(|(p, ..)| *p).collect());
        }
        t.set_prune_horizon(horizon);
        let plan = crate::expr_index::ExprKeyPlan::for_table(t)?;
        let columns = t.schema_shared();
        let indexed = crate::expr_index::indexed_columns(t);
        let (mut at, mut pairs) = (Vec::with_capacity(rows.len()), Vec::new());
        for (pos, old, new) in rows {
            super::not_updated_concurrently(t, *pos, v)?;
            let Some(new) = new else {
                t.mark_row_deleted(*pos, v)?;
                at.push(*pos);
                continue;
            };
            let hot = crate::expr_index::heap_only(&indexed, &old.values, &new.values);
            t.mark_row_updated(*pos, v, hot)?;
            let keys = match &plan {
                Some(plan) => {
                    Some(plan.row_keys(&columns.columns, &new.values, functions.as_ref())?)
                }
                None => None,
            };
            t.insert_with_xmin_keyed(new.clone(), v, keys.as_deref())?;
            pairs.extend(t.link_update(*pos));
            let last = t.rows().len() - 1;
            (moved.to.entry(String::from(table)).or_default()).insert(*pos, last);
            at.push(last);
        }
        self.record_update_pairs(table, pairs);
        Ok(at)
    }

    /// An action acts on every child there is; one that another transaction
    /// committed since a REPEATABLE READ transaction's snapshot is not its
    /// to change.
    fn child_rows_in_snapshot(
        &self,
        table: &str,
        rows: &[(usize, Row<'static>, Option<Row<'static>>)],
    ) -> Result<(), EngineError> {
        let Some(snapshot) = self.frozen_snapshot() else {
            return Ok(());
        };
        let seen = self
            .active_catalog()
            .get_by_key(table)
            .is_none_or(|t| (rows.iter()).all(|(pos, ..)| t.is_row_visible(*pos, &snapshot)));
        if seen {
            return Ok(());
        }
        Err(EngineError::SerializationFailure(alloc::format!(
            "row(s) in \"{}\" were written by a concurrent transaction",
            spg_sql::namespace::display_key(table)
        )))
    }

    fn lock_child_rows(
        &mut self,
        table: &str,
        rows: &[(usize, Row<'static>, Option<Row<'static>>)],
        v: u64,
    ) -> Result<(), EngineError> {
        if self.own_open_tx().is_none() && self.shared.locks.lock().locked_row_count() == 0 {
            return Ok(());
        }
        let Some(t) = self.active_catalog().get_by_key(table) else {
            return Ok(());
        };
        let rel = t.rel_id();
        let ids = |deleted: bool| -> Vec<_> {
            (rows.iter().filter(|(.., new)| new.is_none() == deleted))
                .filter_map(|(pos, ..)| t.rowids().get(*pos).copied())
                .collect()
        };
        let (gone, kept) = (ids(true), ids(false));
        let who = self.lock_identity(v);
        self.lock_dml_rows(rel, &gone, LockMode::Exclusive, who)?;
        self.lock_dml_rows(rel, &kept, LockMode::NoKeyUpdate, who)
    }
}
