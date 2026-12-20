//! The cold rows an UPDATE or DELETE names. A cold row has no header to
//! stamp, so it becomes a hot one first and the statement then treats it as
//! it treats every other row: its foreign keys, triggers, RETURNING, LIMIT.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{IndexKey, Row, StorageError, Table, Value};

use crate::constraints::cold_keys::{ColdKeys, ColdRow, cold_rows_in};
use crate::constraints::{iter_cold_rows_with_pk_key, pk_btree_index};
use crate::eval::EvalContext;
use crate::system_columns::{mentions_system_column, with_system_columns};
use crate::{CancelToken, Engine, EngineError};

mod pins;

/// The table and WHERE of an UPDATE or DELETE.
pub(super) struct Target<'a> {
    pub(super) table: &'a str,
    pub(super) qualified: bool,
    pub(super) alias: Option<&'a str>,
    pub(super) where_: Option<&'a Expr>,
}

/// The cold rows a statement names.
enum Named {
    /// Each row, by its index, key and segment.
    Rows(Vec<(String, IndexKey, u32)>),
    /// What a release before 9.2.0 named: keys of one index, of which it
    /// made one row hot and dropped the others, and whose failures it
    /// ignored.
    Keys(String, Vec<IndexKey>),
}

impl Engine {
    /// Makes the cold rows `target` names hot ones. Asking costs a table
    /// without cold rows nothing: it needs no mutable borrow of it.
    pub(super) fn promote_cold_targets(
        &mut self,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let Some((table, named)) = self.cold_targets(target, cancel)? else {
            return Ok(());
        };
        let catalog = self.active_catalog_mut();
        match named {
            Named::Rows(rows) => {
                for (index, key, segment) in &rows {
                    (catalog.promote_cold_locator(&table, index, key, *segment))
                        .map_err(EngineError::Storage)?;
                }
            }
            Named::Keys(index, keys) => {
                for key in &keys {
                    let _ = catalog.promote_first_cold_row(&table, &index, key);
                }
            }
        }
        Ok(())
    }

    /// Makes the cold rows `clause` updates for `rows` hot ones: those with
    /// the primary key of one. A release before 9.2.0 made none hot, and
    /// replaying its log makes none either.
    pub(super) fn promote_conflicting(
        &mut self,
        table_name: &str,
        clause: &spg_sql::ast::OnConflictClause,
        rows: &[Vec<Value<'static>>],
    ) -> Result<(), EngineError> {
        if crate::replay_mode::older_release()
            || !matches!(clause.action, spg_sql::ast::OnConflictAction::Update { .. })
        {
            return Ok(());
        }
        let catalog = self.active_catalog();
        let Some(cold) = (catalog.get_by_key(table_name)).and_then(|t| ColdKeys::of(catalog, t))
        else {
            return Ok(());
        };
        let held: Vec<ColdRow> = rows.iter().flat_map(|row| cold.holding(row)).collect();
        for c in &held {
            let catalog = self.active_catalog_mut();
            (catalog.promote_cold_locator(table_name, &c.index, &c.key, c.segment))
                .map_err(EngineError::Storage)?;
        }
        Ok(())
    }

    /// Deletes the cold rows `target` names where they are, for a DELETE
    /// that reads none of them again, and for the logs of releases before
    /// 9.2.0, which made no check that could refuse one. The rows deleted.
    pub(super) fn shadow_cold_targets(
        &mut self,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<usize, EngineError> {
        let Some((table, named)) = self.cold_targets(target, cancel)? else {
            return Ok(0);
        };
        let catalog = self.active_catalog_mut();
        let mut deleted = 0;
        match named {
            Named::Rows(rows) => {
                for (index, key, segment) in &rows {
                    deleted += (catalog.shadow_cold_locator(&table, index, key, *segment))
                        .map_err(EngineError::Storage)?;
                }
            }
            Named::Keys(index, keys) => {
                for key in &keys {
                    deleted += catalog.shadow_cold_row(&table, &index, key).unwrap_or(0);
                }
            }
        }
        if deleted > 0 && self.own_open_tx().is_some() {
            self.poison_tx_rebase();
        }
        Ok(deleted)
    }

    /// The key of the table of the cold rows `target` names, and the rows.
    /// A WHERE that pins the primary key reads what the table's map of cold
    /// rows files under it (see [`pins`]). Else one that pins a column by
    /// equality reads only what an index on the column files under the
    /// value, and every other index holding cold rows is read whole.
    fn cold_targets(
        &self,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<Option<(String, Named)>, EngineError> {
        let catalog = self.active_catalog();
        let table = (catalog.get_written(target.table, target.qualified)).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound {
                name: target.table.into(),
            })
        })?;
        if !table.has_cold_rows_fast() {
            return Ok(None);
        }
        let table_key = table.schema().name.clone();
        if crate::replay_mode::older_release() {
            let named = self.cold_keys_as_910(table, target, cancel)?;
            return Ok(named.map(|(index, keys)| (table_key, Named::Keys(index, keys))));
        }
        if let Some(rows) = self.cold_targets_by_key(table, target, cancel)? {
            return Ok(Some((table_key, Named::Rows(rows))));
        }
        let pinned = target
            .where_
            .and_then(|w| self.pinned_column(table, target, w));
        let mut rows = Vec::new();
        for index in table.cold_indices() {
            let cold = match &pinned {
                Some((col, key)) if index.column_position == *col => {
                    cold_rows_in(catalog, table, index, Some(key))
                }
                _ => {
                    let all = cold_rows_in(catalog, table, index, None);
                    self.meeting_where(table, target, all, cancel)?
                }
            };
            rows.extend(cold.into_iter().map(|c| (c.index, c.key, c.segment)));
        }
        Ok(Some((table_key, Named::Rows(rows))))
    }

    /// The cold rows a WHERE pinning every column of the primary key names,
    /// through the table's map of them; `None` where it pins less, or a
    /// column [`pins::pk_keys`] does not take, or the map is incomplete.
    fn cold_targets_by_key(
        &self,
        table: &Table,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<Option<Vec<(String, IndexKey, u32)>>, EngineError> {
        let schema = table.schema();
        let (Some(w), Some(pk)) = (
            target.where_,
            (schema.uniqueness_constraints.iter()).find(|u| u.is_primary_key),
        ) else {
            return Ok(None);
        };
        let alias = target.alias.unwrap_or(target.table);
        let mysql = self.sess().speaks_mysql;
        let Some(keys) = pins::pk_keys(w, table, alias, mysql, &pk.columns) else {
            return Ok(None);
        };
        let catalog = self.active_catalog();
        let Some(cold) = ColdKeys::of(catalog, table).filter(ColdKeys::complete) else {
            return Ok(None);
        };
        debug_assert_eq!(cold.pk(), pk.columns.as_slice());
        let met = self.meeting_where(table, target, cold.pinned(&keys), cancel)?;
        Ok(Some(
            met.into_iter()
                .map(|c| (c.index, c.key, c.segment))
                .collect(),
        ))
    }

    /// The column and key a WHERE of the form `column = value` pins.
    fn pinned_column(
        &self,
        table: &Table,
        target: &Target<'_>,
        w: &Expr,
    ) -> Option<(usize, IndexKey)> {
        crate::index_access::try_pk_predicate(
            w,
            &table.schema().columns,
            target.alias.unwrap_or(target.table),
            self.sess().speaks_mysql,
            table.db_collation(),
        )
    }

    /// What a release before 9.2.0 named: the key a WHERE pinned in the
    /// index on its column, else the keys of the primary key's index whose
    /// rows meet the WHERE, and none for a statement without one.
    fn cold_keys_as_910(
        &self,
        table: &Table,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<Option<(String, Vec<IndexKey>)>, EngineError> {
        let Some(w) = target.where_ else {
            return Ok(None);
        };
        if let Some((col, key)) = self.pinned_column(table, target, w)
            && let Some(index) = table.index_on(col)
        {
            return Ok(Some((index.name.clone(), alloc::vec![key])));
        }
        let Some((_, index)) = pk_btree_index(table) else {
            return Ok(None);
        };
        let rows = iter_cold_rows_with_pk_key(self.active_catalog(), table).into_iter();
        let cold: Vec<ColdRow> = rows
            .map(|(key, row)| {
                let index = index.clone();
                // the segment is not asked for: a key names its rows here
                ColdRow {
                    index,
                    key,
                    segment: 0,
                    row,
                }
            })
            .collect();
        let met = self.meeting_where(table, target, cold, cancel)?;
        Ok(Some((index, met.into_iter().map(|c| c.key).collect())))
    }

    /// The rows of `cold` that meet the WHERE of `target`.
    fn meeting_where(
        &self,
        table: &Table,
        target: &Target<'_>,
        cold: Vec<ColdRow>,
        cancel: CancelToken<'_>,
    ) -> Result<Vec<ColdRow>, EngineError> {
        let Some(w) = target.where_ else {
            return Ok(cold);
        };
        let catalog = self.active_catalog();
        // a cold row has no place or version to show: only its table's OID
        let system = mentions_system_column(w).then(|| {
            let oid = crate::system_catalog::relation_oid(catalog, target.table).unwrap_or(0);
            let mut values = alloc::vec![Value::Null; crate::select::SYSTEM_COLUMNS.len()];
            values[crate::select::SYSTEM_COLUMNS.len() - 1] = Value::BigInt(oid);
            values
        });
        let columns = match system {
            Some(_) => with_system_columns(&table.schema().columns),
            None => table.schema().columns.clone(),
        };
        let session = self.dml_session_for(target.table, target.qualified);
        let search_config = self.session_param("default_text_search_config");
        let ctx = EvalContext::new(&columns, Some(target.alias.unwrap_or(target.table)))
            .with_default_text_search_config(search_config)
            .with_catalog(catalog)
            .with_session(&session);
        let mut met = Vec::new();
        for (n, c) in cold.into_iter().enumerate() {
            if n.is_multiple_of(256) {
                cancel.check()?;
            }
            let mut values = c.row.values.clone();
            values.extend(system.iter().flatten().cloned());
            let row = Row::new(values);
            let value = self.eval_expr_with_correlated(w, &row, &ctx, cancel, None)?;
            if crate::eval::predicate_is_true(&value, "WHERE", ctx.mysql_dialect)? {
                met.push(c);
            }
        }
        Ok(met)
    }
}
