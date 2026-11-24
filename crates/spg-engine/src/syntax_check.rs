//! A message's statements are all parsed before any runs.

use crate::{Engine, EngineError};

impl Engine {
    /// The syntax error of `sql` in this session's dialect. What the parser
    /// refuses for any other reason is refused when the statement runs.
    #[must_use]
    pub fn syntax_error_in(&self, sql: &str) -> Option<EngineError> {
        let e = spg_sql::parser::parse_statement_with(sql, self.sql_dialect()).err()?;
        let e = EngineError::Parse(e);
        let (_, msg) = crate::sqlstate::error_to_wire(&e);
        let msg = msg.strip_prefix("parse: ").unwrap_or(&msg);
        let syntax = msg.starts_with("syntax error at ") || msg.starts_with("unterminated ");
        syntax.then_some(e)
    }
}
