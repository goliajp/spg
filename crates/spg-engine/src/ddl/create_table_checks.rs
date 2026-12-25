//! What CREATE TABLE refuses or skips before it builds the table, and what it does after.

use super::{
    CreateTableStatement, Engine, EngineError, QueryResult, duplicate_column_message,
    first_duplicate,
};
use alloc::string::String;

impl Engine {
    /// CREATE TABLE, then the names and sequences of the table it made. A table `IF NOT EXISTS`
    /// found is not written, not even with the names it has: a transaction's copy of a table it
    /// wrote is what its COMMIT installs, over the rows others committed to it. The two are told
    /// apart by the key in the catalog: a table made elsewhere can have the new one's `rel_id`.
    pub(crate) fn run_create_table(
        &mut self,
        mut stmt: CreateTableStatement,
    ) -> Result<QueryResult, EngineError> {
        stmt.temporary |= self.take_temp_schema(&mut stmt.name, &mut stmt.name_qualified);
        let (name, qualified) = (stmt.name.clone(), stmt.name_qualified);
        let found = |e: &Self| {
            let table = e.active_catalog().get_written(&name, qualified)?;
            Some(table.schema().name.clone())
        };
        let there = found(self);
        let result = self.exec_create_table(stmt)?;
        if let Some(key) = found(self).filter(|key| there.as_ref() != Some(key)) {
            if self.sess().speaks_mysql {
                self.name_mysql_checks(&key);
                self.refuse_mysql_table(&key, None)?;
            } else {
                self.freeze_constraint_names(&key);
                self.make_serial_sequences(&key);
            }
            self.note_index_builds(&key, None);
        }
        self.sync_index_oids();
        Ok(result)
    }

    /// A column named twice (case-insensitively, as in both engines), refused before anything
    /// is created.
    pub(super) fn refuse_repeated_column(
        &self,
        stmt: &CreateTableStatement,
    ) -> Result<(), EngineError> {
        let mysql = self.sess().speaks_mysql;
        match first_duplicate(stmt.columns.iter().map(|c| c.name.as_str()), mysql) {
            Some(dup) => Err(EngineError::Unsupported(duplicate_column_message(
                &dup, mysql,
            ))),
            None => Ok(()),
        }
    }

    /// The same name twice inside one PRIMARY KEY or UNIQUE list of a CREATE TABLE.
    pub(super) fn refuse_repeated_key_column(
        &self,
        stmt: &CreateTableStatement,
    ) -> Result<(), EngineError> {
        let mysql = self.sess().speaks_mysql;
        stmt.table_constraints
            .iter()
            .try_for_each(|tc| repeated_key_column(tc, mysql))
    }

    /// What ALTER TABLE … ADD refuses in a constraint before it looks at the rows.
    pub(super) fn vet_added_constraint(
        &self,
        tbl: &str,
        tc: &spg_sql::ast::TableConstraint,
    ) -> Result<(), EngineError> {
        if let spg_sql::ast::TableConstraint::Check { expr, .. } = tc {
            self.check_table_expr(tbl, expr, crate::expr_names::Place::Row)?;
        }
        // a log replays a key a release before 9.2.0 accepted with a column named twice
        if crate::replay_mode::older_release() {
            return Ok(());
        }
        repeated_key_column(tc, self.sess().speaks_mysql)
    }

    /// `IF NOT EXISTS` over a relation already there: PostgreSQL's skip NOTICE, raised before
    /// the column list is read. A TEMPORARY table is looked for under its session name.
    pub(super) fn skips_existing(
        &mut self,
        stmt: &CreateTableStatement,
    ) -> Result<bool, EngineError> {
        let key = if stmt.temporary {
            let logical = self.temp_logical(&stmt.name, stmt.name_qualified)?;
            self.session_temp_name(&logical)
        } else {
            stmt.name.clone()
        };
        if self.active_catalog().get(&key).is_none() {
            return Ok(false);
        }
        self.notice(alloc::format!(
            "relation \"{}\" already exists, skipping",
            spg_storage::shown_relname(&key)
        ));
        Ok(true)
    }
}

/// A PRIMARY KEY or UNIQUE list naming a column twice. PostgreSQL has its own sentence for this
/// one, measured: `column "a" appears twice in primary key constraint` (42701); MySQL reuses 1060.
fn repeated_key_column(tc: &spg_sql::ast::TableConstraint, mysql: bool) -> Result<(), EngineError> {
    let (cols, kind) = match tc {
        spg_sql::ast::TableConstraint::PrimaryKey { columns, .. } => (columns, "primary key"),
        spg_sql::ast::TableConstraint::Unique { columns, .. } => (columns, "unique"),
        _ => return Ok(()),
    };
    match first_duplicate(cols.iter().map(String::as_str), mysql) {
        Some(dup) if mysql => Err(EngineError::Unsupported(alloc::format!(
            "Duplicate column name '{dup}'"
        ))),
        Some(dup) => Err(EngineError::Unsupported(alloc::format!(
            "column \"{dup}\" appears twice in {kind} constraint"
        ))),
        None => Ok(()),
    }
}
