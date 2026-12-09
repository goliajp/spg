//! A function's or procedure's body: a dollar-quoted string after AS, or
//! the SQL-standard `BEGIN ATOMIC …; END` or `RETURN <expr>`, which are
//! kept as the text of the same statements.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::BodyForm;
use crate::lexer::Token;

impl Parser {
    pub(super) fn parse_routine_body_text(&mut self) -> Result<(String, BodyForm), ParseError> {
        let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
        if matches!(self.peek(), Token::Begin)
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| word(t, "atomic"))
        {
            self.pos += 2;
            let mut stmts: Vec<String> = Vec::new();
            while !word(self.peek(), "end") {
                if matches!(self.peek(), Token::Eof) {
                    return Err(self.err(String::from("syntax error at end of input")));
                }
                stmts.push(self.parse_one_statement()?.to_string());
                while matches!(self.peek(), Token::Semicolon) {
                    self.advance();
                }
            }
            self.advance();
            return Ok((stmts.join(";\n"), BodyForm::Atomic));
        }
        if word(self.peek(), "return") {
            self.advance();
            let text = alloc::format!("SELECT {}", self.parse_expr(0)?);
            return Ok((text, BodyForm::Return));
        }
        // `AS` and the body the lexer made one string of, `$$…$$` or
        // `$tag$…$tag$`
        if !matches!(self.peek(), Token::As) {
            return Err(self.err(alloc::format!(
                "expected AS before function body, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        match self.peek() {
            Token::String(s) => {
                let body = s.clone();
                self.advance();
                Ok((body, BodyForm::Text))
            }
            other => Err(self.err(alloc::format!(
                "expected $$-quoted function body after AS, got {other:?}"
            ))),
        }
    }
}
