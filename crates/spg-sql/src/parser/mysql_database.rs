//! MySQL's CREATE, ALTER and DROP DATABASE.

use alloc::boxed::Box;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;
use crate::mysql_column::MysqlTableOptions;
use crate::mysql_database::MysqlDatabase;

impl Parser {
    fn at_database_word(&self) -> bool {
        self.mysql_dialect
            && matches!(self.peek(), Token::Ident(s)
                if s.eq_ignore_ascii_case("database") || s.eq_ignore_ascii_case("schema"))
    }

    /// At the word after CREATE or ALTER.
    pub(super) fn mysql_database(&mut self, create: bool) -> Result<Option<Statement>, ParseError> {
        if !self.at_database_word() {
            return Ok(None);
        }
        self.advance();
        let if_not_exists = create && self.parse_if_not_exists();
        let named =
            create || (!matches!(self.peek(), Token::Default) && !self.database_option_at(0));
        let name = named.then(|| self.expect_one_ident()).transpose()?;
        let options = self.mysql_database_options()?;
        Ok(Some(Statement::MysqlDatabase(Box::new(MysqlDatabase {
            create,
            if_not_exists,
            name,
            options,
        }))))
    }

    /// At the word after DROP.
    pub(super) fn mysql_drop_database(&mut self) -> Result<Option<Statement>, ParseError> {
        if !self.at_database_word() {
            return Ok(None);
        }
        self.advance();
        let if_exists = self.consume_if_exists();
        let name = self.expect_one_ident()?;
        Ok(Some(Statement::DropDatabase {
            name,
            if_exists,
            force: false,
        }))
    }

    /// Whether the token `n` on starts an option rather than naming the
    /// database; `CHARSET` is a name MySQL lets a database have.
    fn database_option_at(&self, n: usize) -> bool {
        let next = self.show_word(n + 1);
        match self.show_word(n).as_str() {
            "character" | "char" => next == "set",
            "collate" => true,
            "encryption" => matches!(
                self.tokens.get(self.pos + n + 1),
                Some(Token::Eq | Token::String(_))
            ),
            "read" => next == "only",
            _ => false,
        }
    }

    fn mysql_database_options(&mut self) -> Result<MysqlTableOptions, ParseError> {
        let mut options = MysqlTableOptions::default();
        loop {
            let default = matches!(self.peek(), Token::Default);
            let word = self.show_word(usize::from(default));
            let len = match word.as_str() {
                "character" | "char" | "read" => 2,
                "charset" | "collate" | "encryption" => 1,
                _ => return Ok(options),
            };
            for _ in 0..len + usize::from(default) {
                self.advance();
            }
            if matches!(self.peek(), Token::Eq) {
                self.advance();
            }
            match word.as_str() {
                "collate" => options.collation = self.any_word(),
                "read" | "encryption" => {
                    self.advance();
                }
                _ => {
                    let set = self.any_word();
                    self.one_charset(options.charset.as_ref(), set.as_ref())?;
                    options.charset = set;
                }
            }
        }
    }

    /// Refuses a second character set that is not the first.
    pub(super) fn one_charset(
        &self,
        first: Option<&alloc::string::String>,
        second: Option<&alloc::string::String>,
    ) -> Result<(), ParseError> {
        match (first, second) {
            (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => Err(self.err(alloc::format!(
                "Conflicting declarations: 'CHARACTER SET {a}' and 'CHARACTER SET {b}'"
            ))),
            _ => Ok(()),
        }
    }
}
