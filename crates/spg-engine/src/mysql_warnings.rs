//! What SHOW WARNINGS lists of a MySQL session's last statement.

use alloc::string::String;

use alloc::vec::Vec;
use spg_sql::ast::{AlterTableTarget, BinOp, Expr, ModifyColumn, MysqlTableOperation, Statement};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::{Engine, EngineError, MysqlWarning, QueryResult, TxId};

mod binary;
mod conditions;
mod temporal;

impl Engine {
    pub(crate) fn mysql_note(&mut self, code: u16, message: String) {
        self.sess_mut()
            .mysql_stmt_warnings
            .push(crate::MysqlWarning {
                level: "Note",
                code,
                message,
            });
    }

    /// Validate a statement before the MySQL server registers its binary prepared handle.
    ///
    /// # Errors
    /// Returns a declaration, select analysis, or unsupported-statement diagnostic.
    pub fn check_mysql_prepare(&mut self, stmt: &Statement) -> Result<(), EngineError> {
        let unpreparable = match stmt {
            Statement::ShowParameter(name) => ShowDiagnostics::named(name).is_some(),
            Statement::MysqlMaintain(operation, _) => *operation == MysqlTableOperation::Check,
            _ => false,
        };
        if unpreparable {
            let message = "This command is not supported in the prepared statement protocol yet";
            return Err(self.mysql_diagnostic_error(1295, String::from(message)));
        }
        self.check_mysql_temporal_declarations(stmt)?;
        self.check_mysql_prepared_distinct_order(stmt)?;
        crate::collate_assign::mysql_row_operand::check_write(stmt)?;
        if let Statement::Select(select) = stmt {
            crate::collate_assign::mysql_row_operand::check(select)?;
            crate::eval::check_mysql_regexp_collations(self, select)?;
        }
        self.prepare_mysql_condition_reads(stmt)
    }

    pub(crate) fn mysql_diagnostic_error(&mut self, code: u16, message: String) -> EngineError {
        let session = self.sess_mut();
        session.mysql_warnings = alloc::vec![MysqlWarning {
            level: "Error",
            code,
            message: message.clone(),
        }];
        session.mysql_statement_warning_count = 1;
        EngineError::Unsupported(message)
    }

    /// Append numeric declaration warnings to the binary prepare diagnostics area.
    pub fn mysql_prepare_diagnostics(&mut self, stmt: &Statement) -> usize {
        let mut warnings = core::mem::take(&mut self.sess_mut().mysql_warnings);
        match stmt {
            Statement::CreateTable(create) => {
                for column in &create.columns {
                    crate::mysql_decl::number_warnings(column, &mut warnings);
                }
            }
            Statement::AlterTable(alter) => {
                for target in &alter.targets {
                    if let AlterTableTarget::AddColumn { column, .. }
                    | AlterTableTarget::ModifyColumn(ModifyColumn {
                        definition: column, ..
                    }) = target
                    {
                        crate::mysql_decl::number_warnings(column, &mut warnings);
                    }
                }
            }
            _ => {}
        }
        self.set_mysql_prepare_warnings(warnings)
    }

    fn set_mysql_prepare_warnings(&mut self, warnings: Vec<MysqlWarning>) -> usize {
        let count = warnings.len();
        let session = self.sess_mut();
        session.mysql_warnings = warnings;
        session.mysql_statement_warning_count = count;
        count
    }

    /// Opens the transaction a statement with autocommit off begins by itself;
    /// `SHOW WARNINGS` is one, and still lists the statement's before it.
    /// Whether it was opened.
    pub fn begin_implicitly(&mut self, tx: TxId) -> bool {
        let warnings = core::mem::take(&mut self.sess_mut().mysql_warnings);
        let opened = self.execute_in("BEGIN", tx).is_ok();
        self.sess_mut().mysql_warnings = warnings;
        opened
    }
}

#[derive(Clone, Copy)]
enum ShowDiagnostics {
    Warnings,
    Errors,
    WarningCount,
    ErrorCount,
}

impl ShowDiagnostics {
    fn named(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("warnings") {
            Some(Self::Warnings)
        } else if name.eq_ignore_ascii_case("errors") {
            Some(Self::Errors)
        } else if name.eq_ignore_ascii_case("count(*) warnings") {
            Some(Self::WarningCount)
        } else if name.eq_ignore_ascii_case("count(*) errors") {
            Some(Self::ErrorCount)
        } else {
            None
        }
    }

    fn columns(self) -> Vec<ColumnSchema> {
        match self {
            Self::Warnings | Self::Errors => {
                crate::system_catalog::show_parameter_columns("warnings")
            }
            Self::WarningCount => {
                crate::system_catalog::show_parameter_columns("count(*) warnings")
            }
            Self::ErrorCount => alloc::vec![ColumnSchema::new(
                "@@session.error_count",
                DataType::BigInt,
                false
            )],
        }
    }

    fn rows(self, warnings: &[MysqlWarning]) -> Vec<Row<'static>> {
        match self {
            Self::WarningCount => alloc::vec![Row::new(alloc::vec![count_value(warnings.len())])],
            Self::ErrorCount => {
                alloc::vec![Row::new(alloc::vec![count_value(error_count(warnings))])]
            }
            Self::Warnings | Self::Errors => warnings
                .iter()
                .filter(|w| matches!(self, Self::Warnings) || w.level == "Error")
                .map(|w| {
                    Row::new(alloc::vec![
                        Value::text(w.level),
                        Value::Int(i32::from(w.code)),
                        Value::text(w.message.clone()),
                    ])
                })
                .collect(),
        }
    }
}

pub(crate) fn diagnostic_columns(name: &str) -> Option<Vec<ColumnSchema>> {
    ShowDiagnostics::named(name).map(ShowDiagnostics::columns)
}

fn error_count(warnings: &[MysqlWarning]) -> usize {
    warnings.iter().filter(|w| w.level == "Error").count()
}

fn count_value(n: usize) -> Value<'static> {
    Value::BigInt(i64::try_from(n).unwrap_or(i64::MAX))
}

pub(crate) fn variable_count(engine: Option<&Engine>, name: &str) -> Option<Value<'static>> {
    let n = match name {
        "warning_count" => engine.map_or(0, Engine::mysql_warning_count),
        "error_count" => engine.map_or(0, |e| error_count(e.mysql_warnings())),
        _ => return None,
    };
    Some(count_value(n))
}

pub(crate) enum DiagnosticsUpdate {
    Preserve,
    Replace,
    CaptureAssignmentError,
}

impl DiagnosticsUpdate {
    pub(crate) fn replaces(&self) -> bool {
        !matches!(self, Self::Preserve)
    }
}

impl Engine {
    pub(crate) fn mysql_show_diagnostics(&self, name: &str) -> Option<QueryResult> {
        if !self.sess().speaks_mysql {
            return None;
        }
        let show = ShowDiagnostics::named(name)?;
        Some(QueryResult::Rows {
            columns: show.columns(),
            rows: show.rows(self.mysql_warnings()),
        })
    }

    pub(crate) fn mysql_diagnostics_update(&self, stmt: &Statement) -> DiagnosticsUpdate {
        let session = self.sess();
        if !session.speaks_mysql {
            return DiagnosticsUpdate::Replace;
        }
        if matches!(stmt, Statement::ShowParameter(name) if ShowDiagnostics::named(name).is_some())
        {
            return DiagnosticsUpdate::Preserve;
        }
        if session.mysql_strict && is_direct_assignment(stmt) {
            return DiagnosticsUpdate::CaptureAssignmentError;
        }
        DiagnosticsUpdate::Replace
    }

    pub(crate) fn mysql_publish_diagnostics(
        &mut self,
        update: DiagnosticsUpdate,
        result: &Result<QueryResult, EngineError>,
    ) {
        let session = self.sess_mut();
        if !update.replaces() {
            session.mysql_statement_warning_count = 0;
            return;
        }
        // complex assignments can produce conditions in different evaluation phases
        if matches!(update, DiagnosticsUpdate::CaptureAssignmentError)
            && session.mysql_stmt_warnings.is_empty()
            && let Err(EngineError::Unsupported(message)) = result
            && let Some(code) = assignment_error_code(message)
        {
            session.mysql_stmt_warnings.push(MysqlWarning {
                level: "Error",
                code,
                message: message.clone(),
            });
        }
        session.mysql_warnings = core::mem::take(&mut session.mysql_stmt_warnings);
        session.mysql_statement_warning_count = session.mysql_warnings.len();
        session.mysql_error_unlisted =
            result.is_err() && (session.mysql_warnings.last()).is_some_and(|w| w.level != "Error");
    }

    /// The error the last statement failed with, which the wire numbers
    /// and words: listed after the warnings the statement gave before it.
    pub fn mysql_list_error(&mut self, code: u16, message: &str) {
        let session = self.sess_mut();
        if core::mem::take(&mut session.mysql_error_unlisted) {
            session.mysql_warnings.push(MysqlWarning {
                level: "Error",
                code,
                message: String::from(message),
            });
        }
    }
}

fn is_direct_assignment(stmt: &Statement) -> bool {
    match stmt {
        Statement::Insert(i) => {
            i.ctes.is_empty()
                && i.select_source.is_none()
                && i.on_conflict.is_none()
                && i.returning.is_none()
                && !i.mysql_ignore
                && matches!(i.rows.as_slice(), [row] if row.iter().all(is_literal))
        }
        Statement::Update(u) => {
            u.ctes.is_empty()
                && u.from_sources.is_none()
                && u.order_limit.is_none()
                && u.returning.is_none()
                && !u.mysql_ignore
                && u.assignments.iter().all(|(_, val)| is_literal(val))
                && u.where_.as_ref().is_none_or(is_column_literal_eq)
        }
        _ => false,
    }
}

fn is_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::Literal(_))
}

fn is_column_literal_eq(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Binary { lhs, op: BinOp::Eq, rhs }
            if matches!(lhs.as_ref(), Expr::Column(_)) && is_literal(rhs)
    )
}

fn assignment_error_code(message: &str) -> Option<u16> {
    if message.starts_with("Out of range value for column '") {
        Some(1264)
    } else if message.starts_with("Incorrect date value: '") && message.contains(" for column '") {
        Some(1292)
    } else {
        None
    }
}
