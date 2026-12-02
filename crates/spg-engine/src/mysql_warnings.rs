//! What SHOW WARNINGS lists of a MySQL session's last statement.

use alloc::string::String;

use crate::{Engine, TxId};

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
