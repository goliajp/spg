//! The columns a relation in a view's FROM gives its `*`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;

impl Engine {
    /// The column names `name` has as written in a FROM: a table's own, or
    /// a view's output columns, which PostgreSQL 18.6 fixes into a view
    /// over it (`CREATE VIEW vv AS SELECT * FROM v` reads back
    /// `SELECT id, x FROM v`, and keeps two columns when `v` gains a third).
    /// `None` when it names neither.
    pub(super) fn relation_column_names(&self, name: &str, qualified: bool) -> Option<Vec<String>> {
        let cat = self.active_catalog();
        if let Some(table) = cat.get_written(name, qualified) {
            return Some(
                table
                    .schema()
                    .columns
                    .iter()
                    .map(|c| c.name.clone())
                    .collect(),
            );
        }
        let view = cat.view_written(name, qualified)?;
        let spg_sql::ast::Statement::Select(body) =
            spg_sql::parser::parse_statement(&view.body).ok()?
        else {
            return None;
        };
        let columns = self.view_output_columns(&body, &view.columns).ok()?;
        Some(columns.into_iter().map(|(n, _)| n).collect())
    }
}
