use spg_sql::ast::{AlterTableTarget, ColumnTypeName, OnConflictAction, Statement};
use spg_storage::ColumnSchema;

use crate::{Engine, QueryResult};

pub(crate) fn integer_alter_records(
    old: &ColumnSchema,
    new: &ColumnSchema,
    converted: usize,
) -> Option<usize> {
    use crate::show::mysql_int_base_name;
    let before = mysql_int_base_name(old.ty, old.mysql_int_width)?;
    let after = mysql_int_base_name(new.ty, new.mysql_int_width)?;
    if before != after {
        Some(converted)
    } else {
        (old == new).then_some(0)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CommandInfo {
    DropDatabase,
    Records { records: usize, duplicates: usize },
    AlterRecords { records: usize },
    Update { matched: usize, changed: usize },
}

#[derive(Clone, Copy)]
pub(crate) enum InsertConflictInfo {
    Ignore,
    Update,
}

impl InsertConflictInfo {
    pub(crate) fn of(action: &OnConflictAction) -> Option<Self> {
        match action {
            OnConflictAction::Nothing => Some(Self::Ignore),
            OnConflictAction::Update { assignments, .. } if !assignments.is_empty() => {
                Some(Self::Update)
            }
            _ => None,
        }
    }
}

impl Engine {
    pub(crate) fn mysql_note_alter_records(&mut self, records: usize) {
        self.sess_mut().mysql_dml_info = Some(CommandInfo::AlterRecords { records });
    }

    pub(crate) fn mysql_alter_affected(&mut self, subactions: usize) -> usize {
        match self.sess().mysql_dml_info {
            Some(CommandInfo::AlterRecords { records }) if subactions == 1 => records,
            Some(CommandInfo::AlterRecords { .. }) => {
                self.sess_mut().mysql_dml_info = None;
                0
            }
            _ => 0,
        }
    }

    /// Whether this session's client counts the rows an UPDATE matched,
    /// not those it changed (CLIENT_FOUND_ROWS), in its replies and ROW_COUNT().
    pub fn set_mysql_found_rows(&mut self, on: bool) {
        self.sess_mut().mysql_found_rows = on;
    }

    /// An UPDATE's counts; the one its client is told.
    pub(crate) fn mysql_note_update(&mut self, matched: usize, changed: usize) -> usize {
        self.sess_mut().mysql_dml_info = Some(CommandInfo::Update { matched, changed });
        if self.sess().mysql_found_rows {
            matched
        } else {
            changed
        }
    }

    /// `ROW_COUNT()` reads the last successful statement, prepared or not:
    /// the rows a DML's client is told of, -1 for a row-returning one, 0 for DDL.
    pub(crate) fn note_row_count(&mut self, result: &Result<QueryResult, crate::EngineError>) {
        if let Ok(res) = result {
            self.sess_mut().row_count = match res {
                QueryResult::CommandOk { affected, .. } => i64::try_from(*affected).unwrap_or(-1),
                QueryResult::Rows { .. } => -1,
            };
        }
    }

    pub(crate) fn mysql_note_insert_conflicts(
        &mut self,
        conflict: Option<InsertConflictInfo>,
        (inserted, updated, changed): (usize, usize, usize),
        skipped: usize,
    ) {
        if let Some(conflict) = conflict {
            let duplicates = match conflict {
                InsertConflictInfo::Ignore => skipped,
                InsertConflictInfo::Update if self.sess().mysql_found_rows => updated,
                InsertConflictInfo::Update => changed,
            };
            self.sess_mut().mysql_dml_info = Some(CommandInfo::Records {
                records: inserted + updated + skipped,
                duplicates,
            });
        }
    }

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
                    duplicates: 0,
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
                .then_some(CommandInfo::Records {
                    records: 0,
                    duplicates: 0,
                })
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
    pub fn mysql_statement_info(&self) -> Option<alloc::string::String> {
        let session = self.sess();
        let warnings = session.mysql_statement_warning_count;
        match session.mysql_command_info? {
            CommandInfo::DropDatabase => None,
            CommandInfo::Records {
                records,
                duplicates,
            } => Some(alloc::format!(
                "Records: {records}  Duplicates: {duplicates}  Warnings: {warnings}"
            )),
            CommandInfo::AlterRecords { records } => Some(alloc::format!(
                "Records: {records}  Duplicates: 0  Warnings: {warnings}"
            )),
            CommandInfo::Update { matched, changed } => Some(alloc::format!(
                "Rows matched: {matched}  Changed: {changed}  Warnings: {warnings}"
            )),
        }
    }

    pub(crate) fn mysql_finish_command_info(
        &mut self,
        command: Option<CommandInfo>,
        dml_info: Option<CommandInfo>,
        result: &Result<QueryResult, crate::EngineError>,
    ) {
        self.sess_mut().mysql_command_info = match result {
            Ok(QueryResult::CommandOk { affected, .. }) => match command {
                Some(CommandInfo::DropDatabase) => command,
                Some(CommandInfo::Records { records, .. }) if records == *affected => command,
                _ => dml_info,
            },
            _ => None,
        };
    }
}
