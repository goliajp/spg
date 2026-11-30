//! A view's column names as a MySQL statement spelled them. The lexer
//! folds an unquoted name to lower case; MySQL 9 keeps a view's columns as
//! written (`create view v as select a as Def` has a column `Def`), as it
//! keeps a table's.

use alloc::string::String;

use super::{ParseError, Parser};

impl Parser {
    /// `name`, the token at `at`, as the source wrote it when only its case
    /// differs; the source is kept for MySQL alone, so PostgreSQL's folded
    /// name stays.
    pub(super) fn as_written(&self, at: usize, name: String) -> String {
        let raw = self.source_span(at, at);
        let raw = raw.map(|r| r.trim().trim_matches('`').trim_matches('"'));
        raw.filter(|r| r.eq_ignore_ascii_case(&name))
            .map_or(name, String::from)
    }

    /// The next identifier, as a MySQL statement wrote it: an index's or a
    /// constraint's name keeps its case there.
    pub(super) fn written_ident(&mut self) -> Result<String, ParseError> {
        let at = self.pos;
        let name = self.expect_ident_like()?;
        Ok(self.as_written(at, name))
    }

    /// A key's name as written, where MySQL takes `PRIMARY` for the keyword
    /// and finds no name (`RENAME INDEX PRIMARY TO p` is 1064).
    pub(super) fn key_name_not_primary(&mut self) -> Result<String, ParseError> {
        if matches!(self.peek(), super::Token::Ident(s) if s.eq_ignore_ascii_case("primary")) {
            return Err(self.err("expected a key name, got PRIMARY".into()));
        }
        self.written_ident()
    }
}
