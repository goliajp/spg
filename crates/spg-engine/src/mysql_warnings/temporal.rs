use spg_sql::ast::{AlterTableTarget, ColumnDef, Statement};

use crate::{Engine, EngineError, MysqlWarning};

const MAX_TEMPORAL_PRECISION: i64 = 6;

fn excessive_precision(column: &ColumnDef) -> Option<(&str, i64)> {
    let precision = column
        .mysql_written_fsp
        .filter(|&n| n > MAX_TEMPORAL_PRECISION)?;
    Some((column.name.as_str(), precision))
}

fn temporal_declaration_error(stmt: &Statement) -> Option<(&str, i64)> {
    match stmt {
        Statement::CreateTable(create)
            if !create.temporary
                && !create.unlogged
                && create.partition_by.is_none()
                && create.partition_of.is_none()
                && create.inherits.is_empty()
                && create.like_specs.is_empty() =>
        {
            create.columns.iter().find_map(excessive_precision)
        }
        Statement::AlterTable(alter) if !alter.view && !alter.only && !alter.if_exists => {
            alter.targets.iter().find_map(|target| {
                let column = match target {
                    AlterTableTarget::AddColumn {
                        column,
                        if_not_exists: false,
                        ..
                    } => column,
                    AlterTableTarget::ModifyColumn(change) => &change.definition,
                    _ => return None,
                };
                excessive_precision(column)
            })
        }
        _ => None,
    }
}

impl Engine {
    /// Validate temporal precision for MySQL table declarations.
    ///
    /// # Errors
    /// Returns `ER_TOO_BIG_PRECISION` and records it in the session's diagnostics.
    pub fn check_mysql_temporal_declarations(
        &mut self,
        stmt: &Statement,
    ) -> Result<(), EngineError> {
        if !self.in_mysql_dialect() || crate::replay_mode::active() {
            return Ok(());
        }
        let Some((column, precision)) = temporal_declaration_error(stmt) else {
            return Ok(());
        };
        let message = alloc::format!(
            "Too-big precision {precision} specified for '{column}'. Maximum is {MAX_TEMPORAL_PRECISION}."
        );
        let session = self.sess_mut();
        session.mysql_warnings = alloc::vec![MysqlWarning {
            level: "Error",
            code: 1426,
            message: message.clone(),
        }];
        session.mysql_statement_warning_count = 1;
        Err(EngineError::Unsupported(message))
    }
}
