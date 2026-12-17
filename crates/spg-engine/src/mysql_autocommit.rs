//! MySQL's `autocommit`, and the statements that commit the open transaction
//! before they run.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SetValue, Statement};
use spg_storage::keyed_redo::TableChanges;

use crate::mysql_vars::on_or_off;
use crate::{Engine, EngineError};

const NAME: &str = "autocommit";

/// The value a SET gives it: a number or a word that is on or off.
fn value(v: &SetValue) -> Option<bool> {
    match v {
        SetValue::Default => Some(true),
        SetValue::Null => None,
        SetValue::String(s) | SetValue::Ident(s) | SetValue::Number(s) => on_or_off(s),
    }
}

/// The values `stmt` gives it.
fn values(stmt: &Statement) -> impl Iterator<Item = &SetValue> {
    let (one, all): (_, &[(String, SetValue)]) = match stmt {
        Statement::SetParameter { name, value, .. } => (Some((name, value)), &[]),
        Statement::SetParameterList(all) => (None, all),
        _ => (None, &[]),
    };
    (one.into_iter().chain(all.iter().map(|(n, v)| (n, v))))
        .filter(|(n, _)| n.eq_ignore_ascii_case(NAME))
        .map(|(_, v)| v)
}

fn turns_it_on(stmt: &Statement) -> bool {
    // `SET @x = 1, autocommit = 1`
    let beside_a_user_variable = match stmt {
        Statement::SetUserVars(_, settings) => settings.iter().any(|(n, e)| {
            let set = alloc::format!("{e}");
            n == NAME && on_or_off(set.trim_matches('\'')) == Some(true)
        }),
        _ => false,
    };
    beside_a_user_variable || values(stmt).any(|v| value(v) == Some(true))
}

impl Engine {
    /// Whether the session commits each statement by itself.
    #[must_use]
    pub fn mysql_autocommit(&self) -> bool {
        self.session_param(NAME)
            .is_none_or(|v| on_or_off(v) != Some(false))
    }

    /// What refuses `stmt` before it commits the open transaction.
    pub(crate) fn check_before_commit(&mut self, stmt: &Statement) -> Result<(), EngineError> {
        if !self.sess().speaks_mysql {
            return Ok(());
        }
        for v in values(stmt) {
            if let SetValue::String(s) | SetValue::Ident(s) | SetValue::Number(s) = v
                && value(v).is_none()
            {
                return Err(EngineError::Unsupported(alloc::format!(
                    "Variable '{NAME}' can't be set to the value of '{s}'"
                )));
            }
        }
        (self.refuse_mysql_maintenance(stmt))
            .map_err(|(code, message)| self.mysql_diagnostic_error(code, message))
    }

    /// Does `stmt` commit the transaction it is in before it runs?
    pub(crate) fn commits_first(&self, stmt: &Statement) -> bool {
        self.sess().speaks_mysql
            && self.current_tx.is_some_and(|t| self.is_tx_open(t))
            && (stmt.mysql_implicit_commit()
                || (!self.mysql_autocommit() && turns_it_on(stmt))
                // LOCK TABLES commits; UNLOCK TABLES only when it holds tables
                || matches!(stmt, Statement::MysqlLockTables(t) if !t.is_empty() || self.mysql_holds_tables()))
    }

    pub(crate) fn commit_first(&mut self) -> Result<(), EngineError> {
        self.exec_commit()?;
        self.implicit_commit = Some(self.committed_row_changes.take().unwrap_or_default());
        Ok(())
    }

    /// The rows of the transaction the last statement committed before it
    /// ran, none when they were logged as it wrote them; a host logs its
    /// COMMIT ahead of the statement.
    pub fn take_implicit_commit(&mut self) -> Option<Vec<TableChanges>> {
        self.implicit_commit.take()
    }
}
