use spg_sql::ast::{AlterTableTarget, ColumnTypeName, Statement};

use crate::{Engine, QueryResult};

#[derive(Clone, Copy, Debug)]
pub(crate) enum CommandInfo {
    DropDatabase,
    Records { records: usize },
    Update { matched: usize },
}

impl Engine {
    pub(crate) fn mysql_command_shape(&self, stmt: &Statement) -> Option<CommandInfo> {
        if !self.sess().speaks_mysql {
            return None;
        }
        match stmt {
            Statement::DropDatabase { .. } => Some(CommandInfo::DropDatabase),
            Statement::Insert(insert)
                if insert.rows.len() > 1
                    && insert.on_conflict.is_none()
                    && !insert.mysql_ignore =>
            {
                Some(CommandInfo::Records {
                    records: insert.rows.len(),
                })
            }
            Statement::AlterTable(alter) => {
                let [
                    AlterTableTarget::AddColumn {
                        column,
                        if_not_exists: false,
                        position: None,
                    },
                ] = alter.targets.as_slice()
                else {
                    return None;
                };
                // a simple nullable INT addition is instant in MySQL
                (matches!(column.ty, ColumnTypeName::Int)
                    && column.nullable
                    && column.default.is_none()
                    && !column.auto_increment
                    && !column.is_primary_key
                    && !column.is_unique
                    && column.check.is_none()
                    && column.generated_stored_expr.is_none())
                .then_some(CommandInfo::Records { records: 0 })
            }
            _ => None,
        }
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

    /// Whether the completed MySQL command was a successful DROP DATABASE.
    #[must_use]
    pub fn mysql_statement_is_drop_database(&self) -> bool {
        matches!(
            self.sess().mysql_command_info,
            Some(CommandInfo::DropDatabase)
        )
    }

    /// Information from the completed MySQL DML statement, when its counts are available.
    #[must_use]
    pub fn mysql_statement_info(&self, affected: usize) -> Option<alloc::string::String> {
        let session = self.sess();
        let warnings = session.mysql_statement_warning_count;
        match session.mysql_command_info? {
            CommandInfo::DropDatabase => None,
            CommandInfo::Records { records } => Some(alloc::format!(
                "Records: {records}  Duplicates: 0  Warnings: {warnings}"
            )),
            CommandInfo::Update { matched } => Some(alloc::format!(
                "Rows matched: {matched}  Changed: {affected}  Warnings: {warnings}"
            )),
        }
    }

    pub(crate) fn mysql_finish_command_info(
        &mut self,
        command: Option<CommandInfo>,
        matched: Option<usize>,
        result: &Result<QueryResult, crate::EngineError>,
    ) {
        self.sess_mut().mysql_command_info = match result {
            Ok(QueryResult::CommandOk { affected, .. }) => match command {
                Some(CommandInfo::DropDatabase) => command,
                Some(CommandInfo::Records { records }) if records == *affected => command,
                _ => matched.map(|matched| CommandInfo::Update { matched }),
            },
            _ => None,
        };
    }
}
