//! The cold rows an UPDATE or DELETE names. A cold row has no header to
//! stamp, so it becomes a hot one first and the statement then treats it as
//! it treats every other row: its foreign keys, triggers, RETURNING, LIMIT.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{IndexKey, Row, RowLocator, StorageError, Table, Value};

use crate::constraints::{iter_cold_rows_with_pk_key, pk_btree_index};
use crate::eval::EvalContext;
use crate::system_columns::{mentions_system_column, with_system_columns};
use crate::{CancelToken, Engine, EngineError};

/// The table and WHERE of an UPDATE or DELETE.
pub(super) struct Target<'a> {
    pub(super) table: &'a str,
    pub(super) qualified: bool,
    pub(super) alias: Option<&'a str>,
    pub(super) where_: Option<&'a Expr>,
}

impl Engine {
    /// Makes the cold rows `target` names hot ones. Asking costs a table
    /// without cold rows nothing: it needs no mutable borrow of it.
    pub(super) fn promote_cold_targets(
        &mut self,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let Some((table, index, keys)) = self.cold_targets(target, cancel)? else {
            return Ok(());
        };
        for key in &keys {
            let catalog = self.active_catalog_mut();
            (catalog.promote_cold_row(&table, &index, key)).map_err(EngineError::Storage)?;
        }
        Ok(())
    }

    /// Makes the cold rows `clause` updates for `rows` hot ones: those with
    /// the primary key of one.
    pub(super) fn promote_conflicting(
        &mut self,
        table_name: &str,
        clause: &spg_sql::ast::OnConflictClause,
        rows: &[Vec<Value<'static>>],
    ) -> Result<(), EngineError> {
        let updates = matches!(clause.action, spg_sql::ast::OnConflictAction::Update { .. });
        let Some(table) = (self.active_catalog().get_by_key(table_name))
            .filter(|t| updates && t.has_cold_rows_fast())
        else {
            return Ok(());
        };
        let held: Vec<_> = (rows.iter())
            .filter_map(|row| crate::constraints::cold_keys::cold_row_with_key(table, row))
            .collect();
        for (index, key) in &held {
            let catalog = self.active_catalog_mut();
            (catalog.promote_cold_row(table_name, index, key)).map_err(EngineError::Storage)?;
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
        let Some((table, index, keys)) = self.cold_targets(target, cancel)? else {
            return Ok(0);
        };
        let mut deleted = 0;
        for key in &keys {
            let catalog = self.active_catalog_mut();
            deleted +=
                (catalog.shadow_cold_row(&table, &index, key)).map_err(EngineError::Storage)?;
        }
        if deleted > 0 && self.own_open_tx().is_some() {
            self.poison_tx_rebase();
        }
        Ok(deleted)
    }

    /// The key of the table of the cold rows `target` names, the index they
    /// are filed under and their keys in it. No other index of the table has them, and a primary key the
    /// WHERE pins comes back whether or not a cold row has it.
    fn cold_targets(
        &self,
        target: &Target<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<Option<(String, String, Vec<IndexKey>)>, EngineError> {
        let catalog = self.active_catalog();
        let table = catalog
            .get_written(target.table, target.qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: target.table.into(),
                })
            })?;
        if !table.has_cold_rows_fast() {
            return Ok(None);
        }
        let table_key = table.schema().name.clone();
        let primary = pk_btree_index(table).map(|(_, index)| index);
        if let Some(w) = target.where_
            && let Some((col, key)) = crate::index_access::try_pk_predicate(
                w,
                &table.schema().columns,
                target.alias.unwrap_or(target.table),
                self.sess().speaks_mysql,
                table.db_collation(),
            )
            && let Some(index) = table.index_on(col)
            && (index.lookup_eq(&key).iter().any(RowLocator::is_cold)
                || primary.as_ref() == Some(&index.name)
                // releases before 9.2.0 asked whichever index the column has
                || crate::replay_mode::older_release())
        {
            return Ok(Some((table_key, index.name.clone(), alloc::vec![key])));
        }
        let Some(index) = primary else {
            return Ok(None);
        };
        let keys = match target.where_ {
            Some(w) => self.cold_keys_where(table, target, w, cancel)?,
            // releases before 9.2.0 left the cold rows out of a statement
            // without a WHERE
            None if crate::replay_mode::older_release() => Vec::new(),
            None => {
                let rows = iter_cold_rows_with_pk_key(catalog, table);
                rows.into_iter().map(|(key, _)| key).collect()
            }
        };
        Ok(Some((table_key, index, keys)))
    }

    fn cold_keys_where(
        &self,
        table: &Table,
        target: &Target<'_>,
        w: &Expr,
        cancel: CancelToken<'_>,
    ) -> Result<Vec<IndexKey>, EngineError> {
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
        let mut keys = Vec::new();
        for (n, (key, row)) in iter_cold_rows_with_pk_key(catalog, table)
            .into_iter()
            .enumerate()
        {
            if n.is_multiple_of(256) {
                cancel.check()?;
            }
            let mut values = row.values;
            values.extend(system.iter().flatten().cloned());
            let row = Row::new(values);
            let met = self.eval_expr_with_correlated(w, &row, &ctx, cancel, None)?;
            if crate::eval::predicate_is_true(&met, "WHERE", ctx.mysql_dialect)? {
                keys.push(key);
            }
        }
        Ok(keys)
    }
}
