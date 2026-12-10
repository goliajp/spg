//! One argument of a function signature, read the same way by CREATE
//! FUNCTION and by the statements that name a function by its signature
//! (DROP, COMMENT, ALTER, GRANT). They read it two ways before: DROP lost
//! an array's brackets, so `DROP FUNCTION g(int[])` dropped `g(int)`, and
//! both lost a type's schema.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser, is_multiword_type_phrase, unreserved_keyword_text};
use crate::ast::FunctionArgMode;
use crate::lexer::Token;

pub(super) struct SignatureArg {
    pub(super) mode: FunctionArgMode,
    pub(super) name: Option<String>,
    /// As written: its schema kept, `[]` per array dimension, a length or
    /// precision modifier dropped (PostgreSQL drops it from a signature).
    pub(super) ty: String,
}

impl Parser {
    /// `[IN | OUT | INOUT | VARIADIC] [name] type`.
    pub(super) fn parse_signature_arg(&mut self) -> Result<SignatureArg, ParseError> {
        let word_is =
            |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let mode = if matches!(self.peek(), Token::In) {
            self.advance();
            FunctionArgMode::In
        } else if word_is(self.peek(), "out") {
            self.advance();
            FunctionArgMode::Out
        } else if word_is(self.peek(), "inout") {
            self.advance();
            FunctionArgMode::InOut
        } else if word_is(self.peek(), "variadic") {
            self.advance();
            FunctionArgMode::Variadic
        } else {
            FunctionArgMode::In
        };
        let mut words: Vec<String> = Vec::new();
        // whether the last word was quoted, so a keyword type's name names a type of that name
        let mut quoted = false;
        loop {
            let this_quoted = matches!(self.peek(), Token::QuotedIdent(_));
            let Some(mut w) = self.signature_word() else {
                break;
            };
            quoted = this_quoted;
            if matches!(self.peek(), Token::Dot) {
                self.advance();
                let rest = self
                    .signature_word()
                    .ok_or_else(|| self.err(String::from("expected a name after .")))?;
                w = alloc::format!("{w}.{rest}");
            }
            words.push(w);
        }
        if words.is_empty() {
            let got = self.peek().clone();
            return Err(self.err(alloc::format!("expected an argument type, got {got:?}")));
        }
        self.skip_type_modifier();
        let dims = self.consume_array_suffix().matches('[').count();
        let whole = words.join(" ");
        let (name, mut ty) = if words.len() >= 2 && !is_multiword_type_phrase(&whole) {
            (Some(words[0].clone()), words[1..].join(" "))
        } else {
            (None, whole)
        };
        if let Some(e) = super::array_names::internal_array_element(&ty) {
            ty = alloc::format!("{e}[]");
        } else if !ty.contains(['.', ' '])
            && let Some(schema) = self.shadowing_schema_of(&ty, quoted)
        {
            ty = alloc::format!("{schema}.{ty}");
        }
        for _ in 0..dims {
            ty.push_str("[]");
        }
        Ok(SignatureArg { mode, name, ty })
    }

    fn signature_word(&mut self) -> Option<String> {
        let w = match self.peek() {
            Token::Ident(w) | Token::QuotedIdent(w) => w.clone(),
            other => unreserved_keyword_text(other)?,
        };
        self.advance();
        Some(w)
    }

    /// `(type, …)` naming one function: its input arguments' types.
    pub(super) fn parse_function_signature_types(&mut self) -> Result<Vec<String>, ParseError> {
        self.advance(); // (
        let mut types = Vec::new();
        if !matches!(self.peek(), Token::RParen) {
            loop {
                let arg = self.parse_signature_arg()?;
                if !matches!(arg.mode, FunctionArgMode::Out) {
                    types.push(arg.ty);
                }
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
        }
        if matches!(self.peek(), Token::RParen) {
            self.advance();
        }
        Ok(types)
    }
}
