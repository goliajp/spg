//! `DECLARE name [options] CURSOR [{WITH | WITHOUT} HOLD] FOR query`.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::cursor_option::CursorOption;
use crate::lexer::Token;

impl Parser {
    pub(super) fn parse_declare_cursor(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // DECLARE
        let name = self.expect_ident_like()?;
        let options = self.parse_cursor_options()?;
        self.expect_cursor_word("cursor")?;
        let hold = self.at_word("with");
        if hold || self.at_word("without") {
            self.advance();
            self.expect_cursor_word("hold")?;
        }
        if !matches!(self.peek(), Token::For) {
            return Err(self.err(format!(
                "expected FOR before the cursor query, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let from = self.pos;
        let queries = matches!(
            self.peek(),
            Token::Select | Token::Values | Token::LParen | Token::Table
        ) || self.at_word("with");
        if !queries {
            return Err(self.err(format!("expected a query, got {:?}", self.peek())));
        }
        let into = (from..self.tokens.len()).find(|i| self.tokens[*i] == Token::Into);
        let query = self.parse_one_statement()?;
        if !matches!(query, Statement::Select(_)) {
            // a SELECT … INTO, refused at the table it names
            return Err(ParseError {
                message: String::from("SELECT ... INTO is not allowed here"),
                token_pos: into.map_or(from, |i| i + 1),
                body_pos: None,
            });
        }
        Ok(Statement::DeclareCursor {
            name,
            options,
            hold,
            query: Box::new(query),
            source: String::new(),
        })
    }

    fn parse_cursor_options(&mut self) -> Result<Vec<CursorOption>, ParseError> {
        let mut options = Vec::new();
        loop {
            if self.at_word("no") {
                self.advance();
                self.expect_cursor_word("scroll")?;
                options.push(CursorOption::NoScroll);
                continue;
            }
            let Token::Ident(w) = self.peek() else {
                return Ok(options);
            };
            let Some(option) = CursorOption::of_word(w) else {
                return Ok(options);
            };
            self.advance();
            options.push(option);
        }
    }

    pub(super) fn at_word(&self, word: &str) -> bool {
        match self.peek() {
            Token::Ident(w) => w.eq_ignore_ascii_case(word),
            _ => false,
        }
    }

    fn expect_cursor_word(&mut self, word: &str) -> Result<(), ParseError> {
        if !self.at_word(word) {
            return Err(self.err(format!("expected {word}, got {:?}", self.peek())));
        }
        self.advance();
        Ok(())
    }
}
