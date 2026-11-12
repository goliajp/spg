//! A view's column names as a MySQL statement spelled them. The lexer
//! folds an unquoted name to lower case; MySQL 9 keeps a view's columns as
//! written (`create view v as select a as Def` has a column `Def`), as it
//! keeps a table's.

use alloc::string::String;

use super::Parser;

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
}
