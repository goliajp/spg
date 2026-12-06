use spg_sql::ast::Statement;

use crate::{Engine, QueryResult};

#[derive(Clone, Copy, Debug)]
pub(crate) enum CommandInfo {
    Insert { records: usize },
    Update { matched: usize },
}

impl Engine {
    pub(crate) fn mysql_insert_records(&self, stmt: &Statement) -> Option<usize> {
        let Statement::Insert(insert) = stmt else {
            return None;
        };
        (self.sess().speaks_mysql
            && insert.rows.len() > 1
            && insert.on_conflict.is_none()
            && !insert.mysql_ignore)
            .then_some(insert.rows.len())
    }

    pub(crate) fn mysql_update_has_single_target(
        &self,
        stmt: &spg_sql::ast::UpdateStatement,
    ) -> bool {
        self.sess().speaks_mysql
            && stmt.ctes.is_empty()
            && stmt.from_sources.is_none()
            && !stmt.mysql_ignore
            && (stmt.only
                || crate::partition::fanned_out(
                    self.active_catalog(),
                    &stmt.table,
                    stmt.table_qualified,
                )
                .is_none())
    }

    /// Information from the completed MySQL DML statement, when its counts are available.
    #[must_use]
    pub fn mysql_statement_info(&self, affected: usize) -> Option<alloc::string::String> {
        let session = self.sess();
        let warnings = session.mysql_statement_warning_count;
        match session.mysql_command_info? {
            CommandInfo::Insert { records } => Some(alloc::format!(
                "Records: {records}  Duplicates: 0  Warnings: {warnings}"
            )),
            CommandInfo::Update { matched } => Some(alloc::format!(
                "Rows matched: {matched}  Changed: {affected}  Warnings: {warnings}"
            )),
        }
    }

    pub(crate) fn mysql_finish_command_info(
        &mut self,
        records: Option<usize>,
        matched: Option<usize>,
        result: &Result<QueryResult, crate::EngineError>,
    ) {
        self.sess_mut().mysql_command_info = match result {
            Ok(QueryResult::CommandOk { affected, .. }) => match records {
                Some(records) if records == *affected => Some(CommandInfo::Insert { records }),
                _ => matched.map(|matched| CommandInfo::Update { matched }),
            },
            _ => None,
        };
    }
}
