//! `CREATE SEQUENCE s AS name` where the name is a type that is not one of
//! the integer types: the parser knows only the built-in names it lists,
//! so a type a user made (a domain over integer too) or another built-in
//! came back as one that does not exist. It is refused as not an integer
//! type, as PostgreSQL 18.6 refuses it, once the catalog says it exists.

use alloc::string::String;

use spg_sql::lexer::{self, Token};
use spg_sql::parser::ParseError;

use crate::Engine;

impl Engine {
    /// `e`, or the refusal of a sequence type that is not an integer one
    /// when `e` says the type `sql` names after a sequence's AS is missing.
    pub(crate) fn sequence_type_named(&self, sql: &str, e: ParseError) -> ParseError {
        let Some(name) = e
            .message
            .strip_prefix("type \"")
            .and_then(|r| r.strip_suffix("\" does not exist"))
        else {
            return e;
        };
        let Ok(tokens) = lexer::tokenize_with(sql, self.sql_dialect()) else {
            return e;
        };
        let after_as = e.token_pos > 0 && matches!(tokens.get(e.token_pos - 1), Some(Token::As));
        let sequence = tokens[..e.token_pos.min(tokens.len())]
            .iter()
            .any(|t| matches!(t, Token::Ident(w) if w.eq_ignore_ascii_case("sequence")));
        let builtin = crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase()).is_some();
        let exists = builtin || self.active_catalog().user_type_key(name).is_some();
        if !(after_as && sequence && exists) {
            return e;
        }
        ParseError {
            message: String::from("sequence type must be smallint, integer, or bigint"),
            ..e
        }
    }
}
