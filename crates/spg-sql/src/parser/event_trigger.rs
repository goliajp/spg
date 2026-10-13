//! `CREATE`, `ALTER` and `DROP EVENT TRIGGER`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{
    AlterEventTriggerStatement, CreateEventTriggerStatement, DropEventTriggerStatement,
    EventTriggerChange, Statement,
};
use crate::lexer::Token;

impl Parser {
    fn word_is(&self, w: &str) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w))
    }

    /// `EVENT TRIGGER`, consumed.
    fn expect_event_trigger(&mut self) -> Result<(), ParseError> {
        self.expect_keyword_ident("event")?;
        self.expect_keyword_ident("trigger")
    }

    /// `CREATE EVENT TRIGGER …`, at EVENT.
    pub(super) fn parse_create_event_trigger(&mut self) -> Result<Statement, ParseError> {
        self.expect_event_trigger()?;
        let name = self.expect_ident_like()?;
        if !matches!(self.advance(), Token::On) {
            return Err(self.err(String::from("expected ON in CREATE EVENT TRIGGER")));
        }
        let event = self.expect_ident_like()?;
        let mut tags = Vec::new();
        if self.word_is("when") {
            self.advance();
            loop {
                self.expect_keyword_ident("tag")?;
                if !matches!(self.advance(), Token::In) || !matches!(self.advance(), Token::LParen)
                {
                    return Err(self.err(String::from("expected IN ( after TAG")));
                }
                loop {
                    match self.advance() {
                        Token::String(s) => tags.push(s.to_ascii_uppercase()),
                        _ => return Err(self.err(String::from("expected a command tag"))),
                    }
                    match self.advance() {
                        Token::Comma => {}
                        Token::RParen => break,
                        _ => return Err(self.err(String::from("expected , or ) after a tag"))),
                    }
                }
                if !matches!(self.peek(), Token::And) {
                    break;
                }
                self.advance();
            }
        }
        self.expect_keyword_ident("execute")?;
        if !(self.word_is("function") || self.word_is("procedure")) {
            return Err(self.err(String::from("expected FUNCTION or PROCEDURE")));
        }
        self.advance();
        let function = self.expect_routine_name()?;
        if !matches!(self.advance(), Token::LParen) || !matches!(self.advance(), Token::RParen) {
            return Err(self.err(String::from("expected () after the function name")));
        }
        Ok(Statement::CreateEventTrigger(CreateEventTriggerStatement {
            name,
            event,
            tags,
            function,
        }))
    }

    /// `ALTER EVENT TRIGGER …`, past EVENT.
    pub(super) fn parse_alter_event_trigger(&mut self) -> Result<Statement, ParseError> {
        self.expect_keyword_ident("trigger")?;
        let name = self.expect_ident_like()?;
        let change = if self.word_is("disable") {
            self.advance();
            EventTriggerChange::Enabled(b'D')
        } else if self.word_is("enable") {
            self.advance();
            let mode = if self.word_is("replica") {
                b'R'
            } else if self.word_is("always") {
                b'A'
            } else {
                b'O'
            };
            if mode != b'O' {
                self.advance();
            }
            EventTriggerChange::Enabled(mode)
        } else if self.word_is("owner") {
            self.advance();
            if !matches!(self.advance(), Token::To) {
                return Err(self.err(String::from("expected TO after OWNER")));
            }
            EventTriggerChange::Owner(self.expect_ident_like()?)
        } else if self.word_is("rename") {
            self.advance();
            if !matches!(self.advance(), Token::To) {
                return Err(self.err(String::from("expected TO after RENAME")));
            }
            EventTriggerChange::Rename(self.expect_ident_like()?)
        } else {
            return Err(self.err(String::from(
                "expected ENABLE, DISABLE, OWNER TO or RENAME TO",
            )));
        };
        Ok(Statement::AlterEventTrigger(AlterEventTriggerStatement {
            name,
            change,
        }))
    }

    /// `DROP EVENT TRIGGER …`, at EVENT.
    pub(super) fn parse_drop_event_trigger(&mut self) -> Result<Statement, ParseError> {
        self.expect_event_trigger()?;
        let if_exists = self.consume_if_exists();
        let name = self.expect_ident_like()?;
        let cascade = self.word_is("cascade");
        self.consume_until_statement_boundary();
        Ok(Statement::DropEventTrigger(DropEventTriggerStatement {
            name,
            if_exists,
            cascade,
        }))
    }
}
