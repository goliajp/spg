//! CREATE VIEW as a statement reaches the engine, and MySQL's ALTER VIEW,
//! which replaces a view only where there is one.

use alloc::format;

use spg_sql::ast::CreateViewStatement;
use spg_sql::namespace::{database_of, split_key};

use crate::{Engine, EngineError, QueryResult};

/// MySQL 9.7's 1353.
const COUNTS: &str = "In definition of view, derived table or common table expression, \
                      SELECT list and column names list have different column counts";

impl Engine {
    pub(crate) fn exec_create_view_statement(
        &mut self,
        mut s: CreateViewStatement,
    ) -> Result<QueryResult, EngineError> {
        if s.alter {
            self.mysql_altered_view(&s.name)?;
        }
        // MySQL names every column of a view or none; PostgreSQL lets a
        // shorter list name the first ones
        if self.sess().speaks_mysql && !s.columns.is_empty() {
            let body = self.while_defining_view(|e| e.view_output_columns(&s.body, &[]))?;
            if body.len() != s.columns.len() {
                return Err(EngineError::Unsupported(COUNTS.into()));
            }
        }
        // a view in pg_temp reading a temporary relation is noted as one that becomes temporary
        if self.take_temp_schema(&mut s.name, &mut s.name_qualified) {
            if !s.temporary && self.view_reads_temp(&s.body) {
                self.note_temporary_view(&s.name);
            }
            s.temporary = true;
        }
        self.exec_create_view(s)
    }

    /// The view ALTER VIEW redefines must be there: MySQL 9.7 says 1146 for
    /// a missing one and 1347 for a table.
    fn mysql_altered_view(&self, name: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if cat.view(name).is_some() {
            return Ok(());
        }
        let database = self.session_param("spg.database").unwrap_or("spg");
        let shown = format!(
            "{}.{}",
            database_of(name).unwrap_or(database),
            split_key(name).1
        );
        Err(EngineError::Unsupported(if cat.get(name).is_some() {
            format!("'{shown}' is not VIEW")
        } else {
            format!("Table '{shown}' doesn't exist")
        }))
    }
}
