//! A bare type name the search path finds in a schema it lists before
//! `pg_catalog`, as PostgreSQL 18.6 resolves it: with
//! `search_path = s, pg_catalog`, `text` is `s.text` when that type exists.
//! `pg_catalog` comes first only when the path does not list it. A type
//! name the grammar spells with keywords (`integer`, `varchar`,
//! `timestamp`) always names the built-in.

use alloc::string::String;

use super::{Parser, Token};

/// The type names PostgreSQL's grammar turns into a `pg_catalog` name
/// itself when written without quotes.
const KEYWORD_TYPES: &[&str] = &[
    "int",
    "integer",
    "smallint",
    "bigint",
    "real",
    "float",
    "double",
    "decimal",
    "dec",
    "numeric",
    "boolean",
    "bit",
    "character",
    "char",
    "varchar",
    "nchar",
    "national",
    "timestamp",
    "time",
    "interval",
    "json",
];

impl Parser {
    /// The schema the bare type name at the cursor is read in, when the
    /// session's search path finds a user type of that built-in's name
    /// before `pg_catalog`.
    pub(super) fn shadowing_schema(&self) -> Option<String> {
        let (word, quoted) = match self.peek() {
            Token::Ident(w) => (w, false),
            Token::QuotedIdent(w) => (w, true),
            _ => return None,
        };
        if matches!(self.tokens.get(self.pos + 1), Some(Token::Dot)) {
            return None;
        }
        self.shadowing_schema_of(word, quoted)
    }

    /// [`Self::shadowing_schema`] for the type name `word` already read.
    pub(super) fn shadowing_schema_of(&self, word: &str, quoted: bool) -> Option<String> {
        if self.shadowed_types.is_empty() || self.mysql_dialect {
            return None;
        }
        if !quoted && KEYWORD_TYPES.contains(&word) {
            return None;
        }
        (self.shadowed_types.iter())
            .find(|(bare, _)| bare == word)
            .map(|(_, schema)| schema.clone())
    }
}
