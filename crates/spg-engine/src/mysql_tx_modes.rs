//! MySQL's transaction characteristics, as MySQL 9.7 sets them:
//! `SET TRANSACTION …` is the next transaction's alone, and inside one is
//! error 1568; `SET SESSION TRANSACTION …` and `SET transaction_isolation
//! = '…'` are the session's default; `SET GLOBAL …` is the default of the
//! sessions that start after it. SPG took them all as PostgreSQL's `SET
//! TRANSACTION`, which outside a block changes nothing, so a session that
//! asked for READ COMMITTED kept REPEATABLE READ.

use alloc::string::String;

use spg_sql::ast::{IsolationLevel, SetValue, TransactionModes, TxScope};

use crate::{Engine, EngineError, QueryResult};

fn done() -> Result<QueryResult, EngineError> {
    Ok(QueryResult::CommandOk {
        affected: 0,
        modified_catalog: false,
    })
}

impl Engine {
    pub(crate) fn mysql_set_transaction(
        &mut self,
        modes: TransactionModes,
        scope: TxScope,
    ) -> Result<QueryResult, EngineError> {
        match scope {
            TxScope::Session => self.set_session_tx_modes(modes),
            TxScope::Global => {
                let mut global = self.shared.mysql_global_tx.lock();
                global.isolation = modes.isolation.or(global.isolation);
                global.read_only = modes.read_only.or(global.read_only);
            }
            TxScope::Transaction => {
                if self
                    .current_tx
                    .is_some_and(|id| self.tx_catalogs.contains_key(&id))
                {
                    return Err(EngineError::Raised {
                        sqlstate: "25001".into(),
                        message: String::from(
                            "Transaction characteristics can't be changed while a transaction is in progress",
                        ),
                    });
                }
                self.sess_settings_mut().next_tx_modes = Some(modes);
            }
        }
        done()
    }

    fn set_session_tx_modes(&mut self, modes: TransactionModes) {
        if let Some(level) = modes.isolation {
            let v = SetValue::String(String::from(level.as_pg_str()));
            self.set_session_param(String::from("default_transaction_isolation"), v);
        }
        if let Some(ro) = modes.read_only {
            let v = SetValue::String(String::from(if ro { "on" } else { "off" }));
            self.set_session_param(String::from("default_transaction_read_only"), v);
        }
    }

    /// `SET [@@session. | @@global.]transaction_isolation | transaction_read_only = v`
    /// in a MySQL session; `None` for any other name.
    pub(crate) fn mysql_set_tx_var(
        &mut self,
        name: &str,
        value: &SetValue,
    ) -> Option<Result<QueryResult, EngineError>> {
        let lower = name.to_ascii_lowercase();
        let bare = lower.trim_start_matches("@@");
        let (scope, var) = match bare.split_once('.') {
            Some(("global", v)) => (TxScope::Global, v),
            Some(("session", v)) => (TxScope::Session, v),
            _ => (TxScope::Session, bare),
        };
        let text = match value {
            SetValue::String(s) | SetValue::Ident(s) | SetValue::Number(s) => s.as_str(),
            _ => "",
        };
        let refused = || {
            Err(EngineError::Unsupported(alloc::format!(
                "Variable '{var}' can't be set to the value of '{text}'"
            )))
        };
        let mut modes = TransactionModes::default();
        match var {
            "transaction_isolation" => match IsolationLevel::from_mysql_name(text) {
                Some(level) => modes.isolation = Some(level),
                None => return Some(refused()),
            },
            "transaction_read_only" => match text.to_ascii_lowercase().as_str() {
                "1" | "on" | "true" => modes.read_only = Some(true),
                "0" | "off" | "false" => modes.read_only = Some(false),
                _ => return Some(refused()),
            },
            _ => return None,
        }
        Some(self.mysql_set_transaction(modes, scope))
    }

    /// `@@global.transaction_isolation`: the default `SET GLOBAL` gave, or
    /// MySQL's own.
    pub(crate) fn mysql_global_isolation(&self) -> IsolationLevel {
        self.shared
            .mysql_global_tx
            .lock()
            .isolation
            .unwrap_or(IsolationLevel::RepeatableRead)
    }

    /// A MySQL session starts with the defaults `SET GLOBAL` gave.
    pub(crate) fn take_up_mysql_global_tx(&mut self) {
        let global = *self.shared.mysql_global_tx.lock();
        self.set_session_tx_modes(global);
    }

    /// The modes a transaction starting now takes, once, beside its own.
    pub(crate) fn take_next_tx_modes(&mut self) -> TransactionModes {
        self.sess_settings_mut()
            .next_tx_modes
            .take()
            .unwrap_or_default()
    }
}
