use alloc::format;
use alloc::string::String;

use spg_storage::StorageError;

use crate::eval::EvalError;
use crate::{Engine, EngineError};

impl Engine {
    /// MySQL diagnostics emitted by ordered condition analysis and its wire errors.
    pub fn mysql_condition_error_parts(
        e: &EngineError,
        db: &str,
    ) -> Option<(u16, &'static str, String)> {
        let parts = match e {
            EngineError::At { inner, .. } => return Self::mysql_condition_error_parts(inner, db),
            EngineError::Eval(EvalError::TypeMismatch { detail })
                if detail.starts_with("Column '")
                    && detail.contains("' in ")
                    && detail.ends_with(" is ambiguous") =>
            {
                (1052, "23000", detail.clone())
            }

            EngineError::Eval(EvalError::TypeMismatch { detail })
                if detail.starts_with("Unknown column '") =>
            {
                (1054, "42S22", detail.clone())
            }
            EngineError::Unsupported(m)
                if m.starts_with("column \"")
                    && m.contains("\" of relation \"")
                    && m.ends_with("does not exist") =>
            {
                let col = m.split('"').nth(1).unwrap_or_default();
                (
                    1054,
                    "42S22",
                    format!("Unknown column '{col}' in 'field list'"),
                )
            }
            EngineError::Storage(StorageError::TableNotFound { name }) => {
                let name = spg_storage::shown_relname(name);
                let shown = if db.is_empty() {
                    name.into()
                } else {
                    format!("{db}.{name}")
                };
                (1146, "42S02", format!("Table '{shown}' doesn't exist"))
            }
            EngineError::Unsupported(m)
                if m.starts_with("Table '") && m.ends_with("' doesn't exist") =>
            {
                (1146, "42S02", m.clone())
            }
            EngineError::MysqlColumnDenied(message) => (1143, "42000", message.clone()),
            EngineError::Unsupported(m)
                if m.split_once(" command denied to user '")
                    .is_some_and(|(verb, _)| {
                        matches!(
                            verb,
                            "SELECT"
                                | "INSERT"
                                | "UPDATE"
                                | "DELETE"
                                | "DROP"
                                | "REFERENCES"
                                | "TRIGGER"
                        )
                    }) =>
            {
                (1142, "42000", m.clone())
            }
            EngineError::Eval(EvalError::Raised { sqlstate, message }) if sqlstate == "22007" => {
                (1292, "22007", message.clone())
            }
            _ => return None,
        };
        Some(parts)
    }

    pub(crate) fn finish_mysql_condition_error(
        &self,
        error: EngineError,
        wants: Option<&crate::mysql_denial::Wants>,
    ) -> EngineError {
        let error = self.mysql_missing_table(self.mysql_hide_missing(error, wants));
        let db = self.session_param("spg.database").unwrap_or("spg");
        if let Some((code, _, message)) = Self::mysql_condition_error_parts(&error, db) {
            crate::mysql_truncation::note_terminal_error(code, &message);
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use crate::Engine;
    use spg_storage::priv_bits;

    #[test]
    fn command_denial_errno_distinguishes_tables_and_columns() {
        let mut engine = Engine::new();
        engine.set_mysql_dialect(true);
        engine.set_session_user("editor");

        let table = engine.relation_denied("readings", priv_bits::UPDATE);
        assert_eq!(
            Engine::mysql_condition_error_parts(&table, "spg"),
            Some((
                1142,
                "42000",
                "UPDATE command denied to user 'editor'@'localhost' for table 'readings'".into(),
            ))
        );

        let column = engine.column_denied(("readings", "title"), priv_bits::UPDATE);
        assert_eq!(
            Engine::mysql_condition_error_parts(&column, "spg"),
            Some((
                1143,
                "42000",
                "UPDATE command denied to user 'editor'@'localhost' for column 'title' in table 'readings'".into(),
            ))
        );
    }
}
