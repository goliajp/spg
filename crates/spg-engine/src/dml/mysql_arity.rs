//! MySQL's count of an INSERT's values: each row gives exactly as many as
//! the column list names, or, without one, as the table has visible
//! columns, and
//! the first row that does not is named: `Column count doesn't match value
//! count at row 2` (1136). `INSERT INTO t () VALUES ()` names none and
//! gives none.

use spg_sql::ast::{InsertStatement, SelectItem, Statement};

use crate::{Engine, EngineError};

impl Engine {
    pub(super) fn refuse_mysql_arity(&self, stmt: &Statement) -> Result<(), EngineError> {
        let Statement::Insert(s) = stmt else {
            return Ok(());
        };
        let Some(want) = self.mysql_insert_width(s) else {
            return Ok(());
        };
        let items = s.select_source.as_ref().map(|q| &q.items);
        let listed = items.filter(|i| i.iter().all(|i| matches!(i, SelectItem::Expr { .. })));
        let counts = match listed {
            Some(i) => alloc::vec![i.len()],
            None => s.rows.iter().map(alloc::vec::Vec::len).collect(),
        };
        let Some(row) = counts.iter().position(|n| *n != want) else {
            return Ok(());
        };
        // an invalid view has no columns to count, and MySQL refuses it first
        self.refuse_write_through_invalid_view(&s.table)?;
        Err(EngineError::Unsupported(alloc::format!(
            "Column count doesn't match value count at row {}",
            row + 1
        )))
    }

    /// How many values a row of `s` gives; `None` when its table is not
    /// there, which is refused first.
    fn mysql_insert_width(&self, s: &InsertStatement) -> Option<usize> {
        if let Some(c) = &s.columns {
            return Some(c.len());
        }
        match (self.active_catalog()).get_written(&s.table, s.table_qualified) {
            // a table with invisible columns had its visible ones listed already
            Some(t) => Some(t.schema().columns.len()),
            None => (self.active_catalog().has_view(&s.table))
                .then(|| self.view_column_names(&s.table).len()),
        }
    }
}
