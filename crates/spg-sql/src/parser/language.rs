//! `CREATE / ALTER / DROP [PROCEDURAL] LANGUAGE`. PostgreSQL 18.6 makes a
//! language without a HANDLER the extension of that name, so `CREATE
//! [OR REPLACE] LANGUAGE plpgsql` is `CREATE EXTENSION [IF NOT EXISTS]
//! plpgsql`; the languages it ships cannot be dropped.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Statement, ValidateOnlyKind};
use crate::lexer::Token;

impl Parser {
    fn skip_words(&mut self, words: &[&str]) {
        while matches!(self.peek(), Token::Ident(w) if words.iter().any(|k| w.eq_ignore_ascii_case(k)))
        {
            self.advance();
        }
    }

    /// `[TRUSTED] [PROCEDURAL] LANGUAGE <name> …`, after CREATE [OR
    /// REPLACE].
    pub(super) fn parse_create_language(
        &mut self,
        or_replace: bool,
    ) -> Result<Statement, ParseError> {
        self.skip_words(&["trusted", "procedural", "language"]);
        let name = self.expect_ident_like()?;
        let handler = matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("handler"));
        self.consume_until_statement_boundary();
        // a language of its own, which SPG does not run
        if handler {
            return Ok(Statement::Empty);
        }
        let mut names = Vec::new();
        if or_replace {
            names.push(String::new());
        }
        names.push(name);
        Ok(Statement::ValidateOnly {
            kind: ValidateOnlyKind::ExtensionAvailable,
            names,
        })
    }

    /// `DROP [PROCEDURAL] LANGUAGE [IF EXISTS] <name> …`, DROP consumed;
    /// `IF EXISTS` rides as an empty first name.
    pub(super) fn parse_drop_language(&mut self) -> Statement {
        self.skip_words(&["procedural", "language"]);
        let if_exists = self.consume_if_exists();
        let mut names = Vec::new();
        if if_exists {
            names.push(String::new());
        }
        names.extend(self.take_comma_separated_names());
        self.consume_until_statement_boundary();
        Statement::ValidateOnly {
            kind: ValidateOnlyKind::LanguageName,
            names,
        }
    }

    /// `ALTER [PROCEDURAL] LANGUAGE <name> …`, ALTER consumed: the language
    /// must exist.
    pub(super) fn parse_alter_language(&mut self) -> Statement {
        self.skip_words(&["procedural", "language"]);
        let names = self
            .take_comma_separated_names()
            .into_iter()
            .take(1)
            .collect();
        self.consume_until_statement_boundary();
        Statement::ValidateOnly {
            kind: ValidateOnlyKind::LanguageExists,
            names,
        }
    }
}
