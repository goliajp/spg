//! 9.2.0 (S1) — a transaction's writes, logged as the rows it committed.
//!
//! A statement run again at recovery is a different statement (`now()`,
//! `random()` and a sequence answer anew), so rows are logged instead.
//!
//! A transaction in row-redo mode logs nothing until it commits; its
//! COMMIT logs the rows it left behind, addressed by key
//! ([`spg_storage::keyed_redo`]). What cannot be said that way — a
//! statement that has to run in a write section (DDL, a sequence, a
//! trigger, a cascade, a logged call) or one that writes a table with no
//! replica identity or with cold-tier rows — is found before it runs: the
//! host is told [`crate::EngineError::NeedsWriteSection`], logs the rows
//! so far ([`crate::Engine::row_changes_so_far`]), leaves row-redo mode
//! ([`crate::Engine::end_row_redo`]) and goes on logging statements.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::keyed_redo::{KeyedChange, TableChanges};
use spg_storage::{Catalog, Row, Table, Value};

use crate::{EngineError, TxId};

/// An identifier as SQL writes it, quoted whatever it is.
fn quoted(ident: &str) -> String {
    alloc::format!("\"{}\"", ident.replace('"', "\"\""))
}

/// 9.2.0 (N1) — how an autocommit write is taken back after it succeeded,
/// when its log record could not be written or made durable.
#[derive(Debug)]
#[non_exhaustive]
pub enum StatementUndo {
    /// Every row it wrote carries this version: undo the version.
    Version(u64),
    /// It wrote more than rows (a sequence, a trigger's effects …): the database before it.
    Catalog(alloc::boxed::Box<Catalog>),
}

/// The columns that name a row of `t` for a log reader: its primary key,
/// else its first unique key over NOT NULL columns. `None` when it has
/// neither, and then a row of it cannot be named without its position.
pub(crate) fn replica_identity(t: &Table) -> Option<Vec<usize>> {
    let schema = t.schema();
    let ucs = &schema.uniqueness_constraints;
    ucs.iter()
        .find(|u| u.is_primary_key)
        .or_else(|| {
            ucs.iter().find(|u| {
                u.columns
                    .iter()
                    .all(|&c| schema.columns.get(c).is_some_and(|col| !col.nullable))
            })
        })
        .map(|u| u.columns.clone())
}

/// Can a row-redo transaction's writes to `t` be logged as row changes?
pub(crate) fn table_is_row_expressible(t: &Table) -> bool {
    // A cold-tier row has no header to stamp and leaves no trace in the
    // write-set: a DELETE of one edits its locator instead. A temporary
    // (or internal) table's key carries its session's namespace, which the
    // session that reads the log back does not share.
    replica_identity(t).is_some()
        && !t.has_cold_rows_fast()
        && !t.schema().name.starts_with(Catalog::INTERNAL_NAME_MARKER)
}

/// A row key as a map orders it: its values as index keys where each has
/// one, else their printed form.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum KeyForm {
    Keys(Vec<spg_storage::IndexKey>),
    Printed(String),
}

impl KeyForm {
    fn of(key: &[Value<'static>]) -> Self {
        let keys: Option<Vec<_>> = key.iter().map(spg_storage::IndexKey::from_value).collect();
        keys.map_or_else(|| Self::Printed(alloc::format!("{key:?}")), Self::Keys)
    }
}

/// What transaction version `v` left behind in `tables` of `catalog`
/// (its own catalog), as key-addressed changes.
///
/// A row it inserted and then deleted is nothing; a row that existed
/// before it and was replaced by a row with the same key is an update;
/// any other replaced row is a delete, and any other new row an insert.
fn net_changes<'a>(
    catalog: &Catalog,
    tables: impl IntoIterator<Item = &'a String>,
    versions: &[u64],
) -> Result<Vec<TableChanges>, EngineError> {
    let mut out = Vec::new();
    for name in tables {
        let Some(t) = catalog.get_by_key(name) else {
            continue;
        };
        if !versions.iter().any(|&v| t.wrote_as(v)) {
            continue;
        }
        // A transaction's writes are under its own version and its
        // savepoints': together they are what it did.
        let mut ws = spg_storage::TxWriteSet::default();
        for &v in versions {
            let part = t.extract_tx_writeset(v);
            ws.inserted.extend(part.inserted);
            ws.tombstoned.extend(part.tombstoned);
        }
        if ws.inserted.is_empty() && ws.tombstoned.is_empty() {
            continue;
        }
        let key = replica_identity(t).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!(
                "row redo: table {name:?} has no replica identity"
            ))
        })?;
        let project = |row: &[Value<'static>]| -> Vec<Value<'static>> {
            key.iter()
                .map(|&c| row.get(c).cloned().unwrap_or(Value::Null))
                .collect()
        };
        let inserted_rids: BTreeSet<_> = ws.inserted.iter().map(|(rid, _)| *rid).collect();
        let tombstoned_rids: BTreeSet<_> = ws.tombstoned.iter().map(|(rid, _)| *rid).collect();
        // Rows that existed before the transaction and are gone from it.
        let mut deleted: Vec<Vec<Value<'static>>> = Vec::new();
        for &(rid, hint) in &ws.tombstoned {
            if inserted_rids.contains(&rid) {
                continue;
            }
            let row = t.row_of_rowid(rid, hint).ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "row redo: a row {name:?} tombstoned is not in the table"
                ))
            })?;
            deleted.push(project(&row.values));
        }
        // the deleted keys by an ordered form, so each new row finds its key
        // in one look rather than a scan of them all; equality is checked after
        let mut by_key: BTreeMap<KeyForm, Vec<usize>> = BTreeMap::new();
        for (i, d) in deleted.iter().enumerate() {
            by_key.entry(KeyForm::of(d)).or_default().push(i);
        }
        let mut replaced = alloc::vec![false; deleted.len()];
        let mut changes = Vec::new();
        let mut inserts = Vec::new();
        for (rid, row) in ws.inserted {
            if tombstoned_rids.contains(&rid) {
                continue;
            }
            let k = project(&row.values);
            let found = by_key.get_mut(&KeyForm::of(&k)).and_then(|at| {
                let j = at.iter().position(|&i| deleted[i] == k)?;
                Some(at.swap_remove(j))
            });
            if let Some(i) = found {
                replaced[i] = true;
                changes.push(KeyedChange::Update {
                    key: k,
                    row: row.values,
                });
            } else {
                inserts.push(KeyedChange::Insert { row: row.values });
            }
        }
        // Deletes first, so an insert that reuses a deleted row's key finds
        // it free; updates keep their key and cannot collide.
        let mut ordered: Vec<KeyedChange> = (deleted.into_iter().zip(replaced))
            .filter(|(_, r)| !r)
            .map(|(key, _)| KeyedChange::Delete { key })
            .collect();
        ordered.extend(changes);
        ordered.extend(inserts);
        out.push(TableChanges {
            table: name.clone(),
            columns: t.schema().columns.iter().map(|c| c.name.clone()).collect(),
            key,
            changes: ordered,
        });
    }
    Ok(out)
}

impl crate::Engine {
    /// Log transaction `tx`'s writes as row changes at its COMMIT.
    pub fn begin_row_redo(&mut self, tx: TxId) {
        // Without in-place versions a write leaves no stamp to find.
        if !self.mvcc_inplace {
            return;
        }
        // 9.2.0 (N4) — and the transaction writes the committed tables
        // itself: no copy of the database, so no rebase and nothing to
        // install. (A MySQL session's statement-level rollback is a copy of
        // its transaction; it keeps the copy.)
        let mysql = self.sess().speaks_mysql;
        if let Some(st) = self.tx_catalogs.get_mut(&tx)
            && !core::mem::replace(&mut st.row_redo_settled, true)
        {
            st.row_redo = true;
            if !mysql {
                st.in_place = true;
                st.stamped_world = true;
                st.catalog = Catalog::new();
            }
        }
    }

    /// 9.2.0 (N4) — the calling thread's transaction is in place.
    pub(crate) fn own_tx_in_place(&self) -> bool {
        self.own_open_tx()
            .and_then(|t| self.tx_catalogs.get(&t))
            .is_some_and(|s| s.in_place)
    }

    /// A transaction writing more than stamped rows (DDL, a cascade, MERGE …)
    /// is never rebased; an in-place one goes on in a copy of the database.
    pub(crate) fn leave_in_place(&mut self) {
        let Some(tx) = self.own_open_tx() else {
            return;
        };
        let copy = self.own_tx_in_place().then(|| {
            let mut c = self.world.catalog.clone();
            c.clear_dirty_tables();
            c
        });
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.rebase_poisoned = true;
            if let Some(copy) = copy {
                (st.in_place, st.catalog) = (false, copy);
            }
        }
    }

    /// 9.2.0 (S2) — log the next statement, if it runs outside a
    /// transaction and writes only rows a log reader can name, as its rows
    /// ([`Self::take_committed_row_changes`] after it).
    pub fn request_row_redo(&mut self) {
        self.row_redo_requested = true;
    }

    /// At the start of a host's statement that asked for row redo: will
    /// its rows be captured?
    pub(crate) fn autocommit_logs_rows(&mut self, stmt: &mut spg_sql::ast::Statement) -> bool {
        // A write outside a transaction runs in a write section; in a read
        // section it is about to be sent there (and asked for again).
        if !self.mvcc_inplace || self.world.is_shared() || self.own_open_tx().is_some() {
            return false;
        }
        if !self.writes_only_expressible_rows(stmt) {
            return false;
        }
        // The catalog's changed-table record starts here, so that at the
        // end it names what this statement wrote.
        self.active_catalog_mut().clear_dirty_tables();
        true
    }

    /// At the end of such a statement: its rows, or nothing when it failed
    /// (the host logs nothing for it) or they cannot be read (the host
    /// logs its text).
    pub(crate) fn capture_autocommit_rows(&mut self, ok: bool) {
        if !ok {
            return;
        }
        let Some(v) = self.stmt_writer_version else {
            self.committed_row_changes = Some(Vec::new());
            return;
        };
        let cat = self.active_catalog();
        self.committed_row_changes = net_changes(cat, cat.dirty_tables(), &[v]).ok();
    }

    /// How to take back the last autocommit write, once: what a host
    /// whose log record for it failed applies with
    /// [`Self::apply_statement_undo`].
    pub fn take_statement_undo(&mut self) -> Option<crate::StatementUndo> {
        self.statement_undo.take()
    }

    /// Take back an autocommit write whose record could not be logged.
    pub fn apply_statement_undo(&mut self, undo: crate::StatementUndo) {
        match undo {
            crate::StatementUndo::Version(v) => self.undo_version_in_world(v),
            crate::StatementUndo::Catalog(before) => {
                let discarded = core::mem::replace(&mut self.world.catalog, *before);
                // No sequence value is handed out twice.
                self.carry_counters(&discarded, None);
                self.discard_catalog(discarded);
            }
        }
    }

    /// The view a constraint check reads rows under: the latest state, with
    /// this transaction's own writes as its own and every other one still
    /// in flight left out (its inserts are not there, its deletes not done).
    pub(crate) fn check_snapshot(&self) -> spg_storage::snapshot::Snapshot {
        let own = self
            .current_tx
            .and_then(|t| self.tx_writer_versions.get(&t).copied())
            .or(self.stmt_writer_version)
            .unwrap_or(0);
        let subs = self.own_savepoint_versions();
        let others: Vec<u64> = self
            .shared
            .tx_versions
            .lock()
            .active
            .keys()
            .copied()
            .filter(|&v| v != own && !subs.contains(v))
            .collect();
        let mut snap = spg_storage::snapshot::Snapshot::new(
            u64::MAX,
            spg_storage::snapshot::InProgressSet::from_sorted(others),
            0,
            own,
        );
        snap.own_also = subs;
        snap
    }

    /// 9.2.0 (N3) — the tables `sql` writes, as catalog keys, when it can
    /// run in a row section ([`Self::enter_rows`]); `None` when it needs a
    /// write section (or only reads). Asked in a read section; the parse is
    /// kept for the statement's run.
    ///
    /// # Errors
    /// What parsing `sql` raises.
    pub fn row_section_targets(&mut self, sql: &str) -> Result<Option<Vec<String>>, EngineError> {
        let (mut stmt, notices) = self.prepare_noting(sql)?;
        let keys = self.row_section_keys(&mut stmt);
        self.preparsed = Some((String::from(sql), stmt, notices));
        Ok(keys)
    }

    /// [`Self::row_section_targets`] for a statement already parsed (the
    /// extended protocol's).
    pub fn row_section_targets_of(&self, stmt: &spg_sql::ast::Statement) -> Option<Vec<String>> {
        let mut stmt = stmt.clone();
        self.row_section_keys(&mut stmt)
    }

    /// 9.2.0 (N1) — take back writer version `v`'s writes in every table
    /// of the committed database it stamped: a failed autocommit
    /// statement's, or an in-place transaction's that is not committing.
    pub(crate) fn undo_version_in_world(&mut self, v: u64) {
        let written: Vec<String> = self
            .world
            .catalog
            .iter_tables()
            .filter(|t| t.wrote_as(v))
            .map(|t| t.schema().name.clone())
            .collect();
        for key in written {
            if let Some(t) = self.world.catalog.get_by_key_mut(&key) {
                t.undo_version(v);
            }
        }
    }

    /// Stop: the host logs `tx`'s statements from here on.
    pub fn end_row_redo(&mut self, tx: TxId) {
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.row_redo = false;
        }
    }

    /// Whether `tx` is open in row-redo mode.
    #[must_use]
    pub fn tx_row_redo(&self, tx: TxId) -> bool {
        self.tx_catalogs.get(&tx).is_some_and(|st| st.row_redo)
    }

    /// Whether the transaction the calling thread acts in is in row-redo
    /// mode, for the classification of its next statement.
    pub(crate) fn own_tx_row_redo(&self) -> bool {
        self.own_open_tx().is_some_and(|tx| self.tx_row_redo(tx))
    }

    /// The rows transaction `tx` has written so far, as key-addressed
    /// changes: what the host logs before `tx` leaves row-redo mode.
    ///
    /// # Errors
    /// `NoActiveTransaction` when `tx` is not open; `Unsupported` when a
    /// table it wrote cannot name its rows (which the classification
    /// kept it from doing).
    pub fn row_changes_so_far(&self, tx: TxId) -> Result<Vec<TableChanges>, EngineError> {
        let st = self
            .tx_catalogs
            .get(&tx)
            .ok_or(EngineError::NoActiveTransaction)?;
        let Some(&v) = self.tx_writer_versions.get(&tx) else {
            return Ok(Vec::new());
        };
        let versions: Vec<u64> = core::iter::once(v)
            .chain(st.place_savepoints.iter().map(|(_, s)| *s))
            .collect();
        if st.in_place {
            // Its rows are in the committed tables; which ones, the tables
            // say (every stamp is recorded by the table it is in).
            let cat = &self.world.catalog;
            let keys: Vec<String> = cat
                .iter_tables()
                .filter(|t| versions.iter().any(|&x| t.wrote_as(x)))
                .map(|t| t.schema().name.clone())
                .collect();
            return net_changes(cat, &keys, &versions);
        }
        // The catalog's record of what it changed is kept by key, which is
        // what a record must name a table by.
        net_changes(&st.catalog, st.catalog.dirty_tables(), &versions)
    }

    /// If the calling thread's transaction is in row-redo mode, end it
    /// and hold the rows written so far for the host.
    pub(crate) fn hand_over_row_redo(&mut self) -> Result<(), EngineError> {
        let Some(tx) = self.own_open_tx() else {
            return Ok(());
        };
        if !self.tx_row_redo(tx) {
            return Ok(());
        }
        let rows = self.row_changes_so_far(tx)?;
        self.end_row_redo(tx);
        self.row_redo_handover = Some(rows);
        Ok(())
    }

    /// The rows a row-redo transaction had written when its last statement
    /// made it leave row-redo mode, once. The host logs them, inside the
    /// transaction, ahead of that statement.
    pub fn take_row_redo_handover(&mut self) -> Option<Vec<TableChanges>> {
        self.row_redo_handover.take()
    }

    /// At COMMIT, before anything is installed: the changes a row-redo
    /// transaction leaves, held for the host
    /// ([`Self::take_committed_row_changes`]).
    pub(crate) fn capture_committed_row_changes(&mut self, tx: TxId) -> Result<(), EngineError> {
        self.committed_row_changes = None;
        let Some(st) = self.tx_catalogs.get(&tx) else {
            return Ok(());
        };
        if !st.row_redo {
            return Ok(());
        }
        if st.rebase_poisoned {
            return Err(EngineError::Unsupported(
                "row redo: the transaction ran a statement its rows cannot describe".into(),
            ));
        }
        self.committed_row_changes = Some(self.row_changes_so_far(tx)?);
        Ok(())
    }

    /// Whether the last statement left rows for the host to log (so its
    /// text will not be).
    #[must_use]
    pub fn row_changes_pending(&self) -> bool {
        self.committed_row_changes
            .as_ref()
            .is_some_and(|rows| !rows.is_empty())
    }

    /// The row changes of the row-redo transaction the last COMMIT
    /// committed, once.
    pub fn take_committed_row_changes(&mut self) -> Option<Vec<TableChanges>> {
        self.committed_row_changes.take()
    }

    /// A subscriber's view of `tables`: one statement per change, naming
    /// columns by name and each table by its schema and name, for the
    /// subscriber to run under its own constraints — its tables are its
    /// own, and may hold rows the publisher never sent.
    ///
    /// # Errors
    /// `Unsupported` for a table or column the subscriber does not have;
    /// a value its column's type cannot render.
    pub fn row_change_statements(
        &self,
        tables: &[TableChanges],
    ) -> Result<Vec<String>, EngineError> {
        let mut out = Vec::new();
        for tc in tables {
            let t = self.active_catalog().get_by_key(&tc.table).ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "relation \"{}\" does not exist on the subscriber",
                    spg_sql::namespace::display_key(&tc.table)
                ))
            })?;
            let cols = &t.schema().columns;
            let local = |name: &str| {
                cols.iter().find(|c| c.name == name).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "column \"{name}\" of \"{}\" does not exist on the subscriber",
                        spg_sql::namespace::display_key(&tc.table)
                    ))
                })
            };
            let lit = |name: &str, v: &Value<'static>| -> Result<String, EngineError> {
                let ty = local(name)?.ty;
                Ok(
                    crate::substitute::value_to_literal_expr_typed(v.clone(), Some(ty))?
                        .to_string(),
                )
            };
            let (schema, bare) = spg_sql::namespace::split_key(&tc.table);
            let target = alloc::format!("{}.{}", quoted(schema), quoted(bare));
            // The subscriber computes its own generated columns.
            let written: Vec<usize> = (0..tc.columns.len())
                .filter(|&i| local(&tc.columns[i]).is_ok_and(|c| c.generated_stored_expr.is_none()))
                .collect();
            let key_match = |key: &[Value<'static>]| -> Result<String, EngineError> {
                let mut parts = Vec::new();
                for (&pos, v) in tc.key.iter().zip(key) {
                    let name = &tc.columns[pos];
                    parts.push(alloc::format!("{} = {}", quoted(name), lit(name, v)?));
                }
                Ok(parts.join(" AND "))
            };
            for change in &tc.changes {
                out.push(match change {
                    KeyedChange::Insert { row } => {
                        let names: Vec<String> =
                            written.iter().map(|&i| quoted(&tc.columns[i])).collect();
                        let values = written
                            .iter()
                            .map(|&i| lit(&tc.columns[i], &row[i]))
                            .collect::<Result<Vec<_>, _>>()?;
                        alloc::format!(
                            "INSERT INTO {target} ({}) VALUES ({})",
                            names.join(", "),
                            values.join(", ")
                        )
                    }
                    KeyedChange::Update { key, row } => {
                        let sets = written
                            .iter()
                            .map(|&i| {
                                Ok(alloc::format!(
                                    "{} = {}",
                                    quoted(&tc.columns[i]),
                                    lit(&tc.columns[i], &row[i])?
                                ))
                            })
                            .collect::<Result<Vec<_>, EngineError>>()?;
                        alloc::format!(
                            "UPDATE {target} SET {} WHERE {}",
                            sets.join(", "),
                            key_match(key)?
                        )
                    }
                    KeyedChange::Delete { key } => {
                        alloc::format!("DELETE FROM {target} WHERE {}", key_match(key)?)
                    }
                    _ => {
                        return Err(EngineError::Unsupported(
                            "row redo: a change of an unknown kind".into(),
                        ));
                    }
                });
            }
        }
        Ok(out)
    }

    /// Replay: apply `tables` inside transaction `tx`, or as a transaction
    /// of their own when it is `None`. A change whose row is not there is
    /// refused, never skipped: the log and the data have parted.
    ///
    /// # Errors
    /// `Unsupported` for a missing table or row; whatever storage raises.
    pub fn replay_row_changes(
        &mut self,
        tx: Option<TxId>,
        tables: &[TableChanges],
    ) -> Result<(), EngineError> {
        let Some(tx) = tx else {
            let own = self.alloc_tx_id();
            self.execute_in("BEGIN", own)?;
            if let Err(e) = self.apply_row_changes(own, tables) {
                let _ = self.execute_in("ROLLBACK", own); // the refusal is the error that matters
                return Err(e);
            }
            self.execute_in("COMMIT", own)?;
            return Ok(());
        };
        self.apply_row_changes(tx, tables)
    }

    fn apply_row_changes(&mut self, tx: TxId, tables: &[TableChanges]) -> Result<(), EngineError> {
        let saved = self.current_tx;
        self.current_tx = Some(tx);
        let result = self.apply_row_changes_in(tx, tables);
        self.current_tx = saved;
        result
    }

    fn apply_row_changes_in(
        &mut self,
        tx: TxId,
        tables: &[TableChanges],
    ) -> Result<(), EngineError> {
        let v = *self
            .tx_writer_versions
            .get(&tx)
            .ok_or(EngineError::NoActiveTransaction)?;
        for tc in tables {
            let (plan, columns) = {
                let t = self.active_catalog().get_by_key(&tc.table).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "row redo: table \"{}\" does not exist",
                        tc.table
                    ))
                })?;
                (
                    crate::expr_index::ExprKeyPlan::for_table(t)?,
                    t.schema().columns.clone(),
                )
            };
            if let Some(st) = self.tx_catalogs.get_mut(&tx) {
                st.touched_tables.insert(tc.table.clone());
            }
            for change in &tc.changes {
                let (target, row) = match change {
                    KeyedChange::Insert { row } => (None, Some(row)),
                    KeyedChange::Update { key, row } => (Some(key), Some(row)),
                    KeyedChange::Delete { key } => (Some(key), None),
                    _ => {
                        return Err(EngineError::Unsupported(
                            "row redo: a change of an unknown kind".into(),
                        ));
                    }
                };
                let pos = match target {
                    Some(key) => {
                        let refs: Vec<&Value<'static>> = key.iter().collect();
                        let table = self.active_catalog().get_by_key(&tc.table);
                        Some(
                            table
                                .and_then(|t| {
                                    crate::constraints::lookup_row_position_in(
                                        t,
                                        &tc.key,
                                        &refs,
                                        &self.check_snapshot(),
                                    )
                                })
                                .ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "row redo: no row of {:?} has key {key:?}",
                                        tc.table
                                    ))
                                })?,
                        )
                    }
                    None => None,
                };
                let keys = match (&plan, row) {
                    (Some(p), Some(r)) => {
                        Some(p.row_keys(&columns, r, Some(self.active_catalog()))?)
                    }
                    _ => None,
                };
                let table = self
                    .active_catalog_mut()
                    .get_by_key_mut(&tc.table)
                    .ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            "row redo: table \"{}\" does not exist",
                            tc.table
                        ))
                    })?;
                if let Some(pos) = pos {
                    table
                        .mark_row_deleted(pos, v)
                        .map_err(EngineError::Storage)?;
                }
                if let Some(row) = row {
                    table
                        .insert_with_xmin_keyed(Row::new(row.clone()), v, keys.as_deref())
                        .map_err(EngineError::Storage)?;
                    if let Some(pos) = pos {
                        table.link_update(pos); // a statement waiting on the row follows it
                    }
                }
            }
        }
        Ok(())
    }
}
