//! `DISCARD TEMP` (and `DISCARD ALL`): this session's temporary views,
//! tables and sequences dropped with whatever depends on them, quietly, as
//! PostgreSQL 18.6 empties the session's temporary schema.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Engine, EngineError};

fn quoted(name: &str) -> String {
    alloc::format!("\"{}\"", name.replace('"', "\"\""))
}

impl Engine {
    pub(crate) fn discard_temp(&mut self) -> Result<(), EngineError> {
        let bag = self.sess();
        let mut drops: Vec<String> = Vec::new();
        let kinds = [
            ("VIEW", &bag.temp_views),
            ("TABLE", &bag.temp_tables),
            ("SEQUENCE", &bag.temp_sequences),
        ];
        for (kind, names) in kinds {
            for n in names {
                drops.push(alloc::format!(
                    "DROP {kind} IF EXISTS pg_temp.{} CASCADE",
                    quoted(n)
                ));
            }
        }
        let notices = self.sess().pending_notices.len();
        // inside this statement's transaction, so a ROLLBACK brings them back
        for sql in drops {
            let stmt = spg_sql::parser::parse_statement(&sql).map_err(EngineError::Parse)?;
            self.execute_stmt_with_cancel(stmt, crate::CancelToken::none())?;
        }
        self.sess_mut().pending_notices.truncate(notices);
        Ok(())
    }
}
