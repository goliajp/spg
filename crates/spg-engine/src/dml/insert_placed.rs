//! An INSERT, and where its rows stand in the statement the user wrote: a
//! partition's rows are its parent's, and MySQL numbers them as there.

use spg_sql::ast::InsertStatement;

use crate::{Engine, EngineError, QueryResult};

/// The place of each row of an INSERT in the statement the user wrote, from
/// 1; `None` when they are its own rows, in order.
#[derive(Clone, Copy, Default)]
pub(super) struct RowPlaces<'a>(pub(super) Option<&'a [usize]>);

impl RowPlaces<'_> {
    /// The place of the INSERT's `i`th row, from 0.
    pub(super) fn nth(self, i: usize) -> usize {
        self.0.map_or(i + 1, |p| p[i])
    }
}

impl Engine {
    pub(crate) fn exec_insert(
        &mut self,
        stmt: InsertStatement,
    ) -> Result<QueryResult, EngineError> {
        self.exec_insert_placed(stmt, RowPlaces::default())
    }

    /// [`Engine::exec_insert`] of rows that stand at `places`.
    pub(super) fn exec_insert_placed(
        &mut self,
        mut stmt: InsertStatement,
        places: RowPlaces<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.refuse_write_through_invalid_view(&stmt.table)?;
        crate::insert_fields::fold(&mut stmt, self.active_catalog())?;
        self.assign_insert(&mut stmt)?;
        self.spell_exactly(&mut stmt.table, stmt.table_qualified);
        // a NOT NULL rejection names the relation (the storage layer has
        // no table name), and a violation is reported on the table
        let table = stmt.table.clone();
        self.bump_table_change(&table);
        let key = self.target_key(&table, stmt.table_qualified);
        (self.insert_giving_back(stmt, places)).map_err(|e| super::enrich_not_null(e, &key))
    }
}
