//! User-defined operators: their use in an expression, `CREATE OPERATOR`
//! and `DROP OPERATOR`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{
    AlterOperatorAction, AlterOperatorStatement, CreateOperatorStatement, DropOperatorStatement,
    Expr, SrcToken, Statement,
};
use crate::lexer::Token;

mod names;
use names::operator_text;

/// The rung PostgreSQL gives every other operator: tighter than the
/// comparisons, looser than `+` / `-`.
pub(super) const OP_RUNG: u8 = 6;

impl Parser {
    /// A user operator ahead: its key and the position past it, for a
    /// bare `===`, or for `OPERATOR(schema.===)` and `OPERATOR(schema.+)`.
    pub(super) fn peek_user_operator(&self) -> Option<(String, usize)> {
        if let Token::Op(s) = self.peek() {
            return Some((s.clone(), self.pos + 1));
        }
        let (name, end, builtin) = self.peek_operator_name()?;
        // `OPERATOR(pg_catalog.op)` keeps its schema for the engine, which refuses an
        // extension's operand; before ANY / ALL it is the built-in's own form
        let quantified = matches!(self.tokens.get(end + 1), Some(Token::LParen))
            && match self.tokens.get(end) {
                Some(Token::All) => true,
                Some(Token::Ident(w)) => matches!(w.to_ascii_lowercase().as_str(), "any" | "some"),
                _ => false,
            };
        let catalog = name.starts_with("pg_catalog\0") && !quantified;
        (!builtin || catalog).then_some((name, end))
    }

    /// `OPERATOR([schema.]op)` ahead: its key, the position past it, and
    /// whether it names a built-in, a built-in spelling being a user
    /// operator only in a schema of its own.
    pub(super) fn peek_operator_name(&self) -> Option<(String, usize, bool)> {
        let (end, tok) = self.peek_explicit_operator()?;
        let schema = match (self.tokens.get(self.pos + 2), self.tokens.get(self.pos + 3)) {
            (Some(Token::Ident(s) | Token::QuotedIdent(s)), Some(Token::Dot)) => Some(s),
            _ => None,
        };
        let builtin = !matches!(tok, Token::Op(_)) && schema.is_none_or(|s| s == "pg_catalog");
        let op = operator_text(&tok)?;
        let name = match schema {
            Some(s) => alloc::format!("{s}{}{op}", crate::namespace::SEP),
            None => op,
        };
        Some((name, end, builtin))
    }

    /// `lhs op rhs` for a user operator ahead that binds at `min_prec`.
    pub(super) fn parse_user_binary(
        &mut self,
        lhs: &Expr,
        min_prec: u8,
    ) -> Result<Option<Expr>, ParseError> {
        let Some((name, end)) = self.peek_user_operator() else {
            return Ok(None);
        };
        if OP_RUNG < min_prec {
            return Ok(None);
        }
        let token = SrcToken::at(self.pos);
        self.pos = end;
        let right = self.parse_expr(OP_RUNG + 1)?;
        Ok(Some(Expr::UserOperator {
            name,
            left: Some(Box::new(lhs.clone())),
            right: Box::new(right),
            token,
        }))
    }

    /// `op rhs`, a user prefix operator.
    pub(super) fn parse_user_prefix(&mut self) -> Result<Expr, ParseError> {
        let Some((name, end)) = self.peek_user_operator() else {
            return Err(self.err(String::from("expected an operator")));
        };
        let token = SrcToken::at(self.pos);
        self.pos = end;
        let right = self.parse_expr(OP_RUNG + 1)?;
        Ok(Expr::UserOperator {
            name,
            left: None,
            right: Box::new(right),
            token,
        })
    }

    /// An operator's name as `CREATE` / `DROP OPERATOR` write it: `[schema.]op`, as a key.
    fn parse_operator_name(&mut self) -> Result<String, ParseError> {
        let schema = match (self.peek().clone(), self.tokens.get(self.pos + 1)) {
            (Token::Ident(s) | Token::QuotedIdent(s), Some(Token::Dot)) => {
                self.pos += 2;
                Some(s)
            }
            _ => None,
        };
        // a word is a schema that a `.` must follow, so the error is at what
        // follows it, as PostgreSQL's grammar reports it
        if schema.is_none() && matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_)) {
            self.advance();
            return Err(self.err(String::from("expected . after the schema name")));
        }
        let op = operator_text(self.peek())
            .ok_or_else(|| self.err(String::from("expected an operator name")))?;
        self.advance();
        Ok(match schema {
            Some(s) => alloc::format!("{s}{}{op}", crate::namespace::SEP),
            None => op,
        })
    }

    /// An operator a parameter names: `op` or `OPERATOR(schema.op)`.
    fn parse_operator_ref(&mut self) -> Result<String, ParseError> {
        if let Some((end, tok)) = self.peek_explicit_operator() {
            let schema = match (self.tokens.get(self.pos + 2), self.tokens.get(self.pos + 3)) {
                (Some(Token::Ident(s) | Token::QuotedIdent(s)), Some(Token::Dot)) => {
                    Some(s.clone())
                }
                _ => None,
            };
            let op = operator_text(&tok)
                .ok_or_else(|| self.err(String::from("expected an operator name")))?;
            self.pos = end;
            return Ok(match schema {
                Some(s) => alloc::format!("{s}{}{op}", crate::namespace::SEP),
                None => op,
            });
        }
        self.parse_operator_name()
    }

    /// `CREATE OPERATOR`, at OPERATOR. `CLASS` and `FAMILY` stay accepted and ignored, as before.
    pub(super) fn parse_create_operator(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // OPERATOR
        if self.at_operator_class_or_family() {
            self.consume_until_statement_boundary();
            return Ok(Statement::Empty);
        }
        let name = self.parse_operator_name()?;
        let op = crate::namespace::bare_of(&name);
        if !self.mysql_dialect && !self.older_release && op.len() > super::truncate::MAX_NAME_BYTES
        {
            return Err(self.err_at(
                self.consumed_pos(),
                alloc::format!("operator too long at or near \"{op}\""),
            ));
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(String::from("expected ( after the operator name")));
        }
        let mut stmt = CreateOperatorStatement {
            name,
            left: None,
            right: None,
            function: None,
            commutator: None,
            negator: None,
            options: Vec::new(),
        };
        for (word, value) in self.parse_operator_attributes()? {
            match word.as_str() {
                "leftarg" => stmt.left = value,
                "rightarg" => stmt.right = value,
                "function" | "procedure" => stmt.function = value,
                "commutator" => stmt.commutator = value,
                "negator" => stmt.negator = value,
                _ => stmt.options.push((word, value)),
            }
        }
        Ok(Statement::CreateOperator(stmt))
    }

    /// `DROP OPERATOR`, at OPERATOR.
    pub(super) fn parse_drop_operator(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // OPERATOR
        if self.at_operator_class_or_family() {
            self.consume_until_statement_boundary();
            return Ok(Statement::Empty);
        }
        let if_exists = self.consume_if_exists();
        let mut operators = Vec::new();
        loop {
            operators.push(self.parse_operator_signature()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        let cascade = matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("cascade"));
        self.consume_until_statement_boundary();
        Ok(Statement::DropOperator(DropOperatorStatement {
            operators,
            if_exists,
            cascade,
        }))
    }

    /// `name (left | NONE, right)`.
    fn parse_operator_signature(&mut self) -> Result<(String, Option<String>, String), ParseError> {
        let name = self.parse_operator_name()?;
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(String::from("expected ( after the operator name")));
        }
        self.advance();
        let left = if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("none")) {
            self.advance();
            None
        } else {
            Some(self.parse_signature_arg()?.ty)
        };
        if !matches!(self.peek(), Token::Comma) {
            return Err(self.err(String::from("missing argument")));
        }
        self.advance();
        let right = self.parse_signature_arg()?.ty;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(String::from("expected ) after the operator's types")));
        }
        self.advance();
        Ok((name, left, right))
    }

    /// `ALTER OPERATOR …`, past OPERATOR. `CLASS` and `FAMILY` stay accepted and ignored.
    pub(super) fn parse_alter_operator(&mut self) -> Result<Statement, ParseError> {
        if self.at_operator_class_or_family() {
            self.consume_until_statement_boundary();
            return Ok(Statement::Empty);
        }
        let (name, left, right) = self.parse_operator_signature()?;
        let action = if self.peek_keyword_ident("owner") {
            AlterOperatorAction::Owner(self.parse_owner_to_role()?)
        } else {
            self.expect_keyword_ident("set")?;
            if self.peek_keyword_ident("schema") {
                self.advance();
                AlterOperatorAction::Schema(self.expect_ident_like()?)
            } else {
                if !matches!(self.peek(), Token::LParen) {
                    return Err(self.err(String::from("expected SCHEMA or ( after SET")));
                }
                let opts = self.parse_operator_attributes()?;
                AlterOperatorAction::Set(opts)
            }
        };
        Ok(Statement::AlterOperator(AlterOperatorStatement {
            name,
            left,
            right,
            action,
        }))
    }

    /// `(attribute [= value], …)`, at `(`, as `CREATE OPERATOR` and
    /// `ALTER OPERATOR … SET` write them: keys folded, each value read as
    /// its attribute takes one, `None` for one written bare or as `NONE`.
    fn parse_operator_attributes(&mut self) -> Result<Vec<(String, Option<String>)>, ParseError> {
        self.advance(); // (
        let mut out = Vec::new();
        loop {
            let word = match self.advance() {
                Token::Ident(s) | Token::QuotedIdent(s) => s.to_ascii_lowercase(),
                t => match crate::lexer::keyword_text(&t) {
                    Some(k) => k.to_ascii_lowercase(),
                    None => return Err(self.err(String::from("expected an operator attribute"))),
                },
            };
            let value = if !matches!(self.peek(), Token::Eq) {
                None
            } else if matches!(self.advance(), Token::Eq) && self.peek_keyword_ident("none") {
                self.advance();
                None
            } else {
                Some(match word.as_str() {
                    "leftarg" | "rightarg" => self.parse_signature_arg()?.ty,
                    "commutator" | "negator" => self.parse_operator_ref()?,
                    "hashes" | "merges" => match self.advance() {
                        Token::Ident(s) | Token::QuotedIdent(s) | Token::String(s) => s,
                        Token::True => String::from("true"),
                        Token::False => String::from("false"),
                        Token::Integer(n) => alloc::format!("{n}"),
                        _ => return Err(self.err(String::from("expected a value"))),
                    },
                    _ => self.expect_routine_name()?,
                })
            };
            out.push((word, value));
            match self.advance() {
                Token::Comma => {}
                Token::RParen => return Ok(out),
                _ => return Err(self.err(String::from("expected , or )"))),
            }
        }
    }

    fn at_operator_class_or_family(&self) -> bool {
        matches!(self.peek(), Token::Ident(s)
            if s.eq_ignore_ascii_case("class") || s.eq_ignore_ascii_case("family"))
    }
}
