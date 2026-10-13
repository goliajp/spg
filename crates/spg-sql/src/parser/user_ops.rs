//! User-defined operators: their use in an expression, `CREATE OPERATOR`
//! and `DROP OPERATOR`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CreateOperatorStatement, DropOperatorStatement, Expr, Statement};
use crate::lexer::Token;

/// The rung PostgreSQL gives every other operator: tighter than the
/// comparisons, looser than `+` / `-`.
const OP_RUNG: u8 = 6;

/// The text of an operator token, for the name `CREATE OPERATOR` takes.
fn operator_text(tok: &Token) -> Option<String> {
    let s = match tok {
        Token::Op(s) => return Some(s.clone()),
        Token::Plus => "+",
        Token::Minus => "-",
        Token::Star => "*",
        Token::Slash => "/",
        Token::Percent => "%",
        Token::Caret => "^",
        Token::Eq => "=",
        Token::Lt => "<",
        Token::Gt => ">",
        Token::LtEq => "<=",
        Token::GtEq => ">=",
        Token::NotEq => "<>",
        Token::Tilde => "~",
        Token::Amp => "&",
        Token::Pipe => "|",
        Token::Hash => "#",
        Token::Concat => "||",
        Token::TsMatch => "@@",
        Token::TsMatchOld => "@@@",
        Token::JsonContains => "@>",
        Token::JsonContainedBy => "<@",
        Token::DoubleTilde => "~~",
        _ => return None,
    };
    Some(String::from(s))
}

impl Parser {
    /// A user operator ahead: its key and the position past it, for a
    /// bare `===` or for `OPERATOR(schema.===)`.
    fn peek_user_operator(&self) -> Option<(String, usize)> {
        if let Token::Op(s) = self.peek() {
            return Some((s.clone(), self.pos + 1));
        }
        let (end, Token::Op(op)) = self.peek_explicit_operator()? else {
            return None;
        };
        let schema = match (self.tokens.get(self.pos + 2), self.tokens.get(self.pos + 3)) {
            (Some(Token::Ident(s) | Token::QuotedIdent(s)), Some(Token::Dot)) => Some(s),
            _ => None,
        };
        let name = match schema {
            Some(s) => alloc::format!("{s}{}{op}", crate::namespace::SEP),
            None => op,
        };
        Some((name, end))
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
        self.pos = end;
        let right = self.parse_expr(OP_RUNG + 1)?;
        Ok(Some(Expr::UserOperator {
            name,
            left: Some(Box::new(lhs.clone())),
            right: Box::new(right),
        }))
    }

    /// `op rhs`, a user prefix operator.
    pub(super) fn parse_user_prefix(&mut self) -> Result<Expr, ParseError> {
        let Some((name, end)) = self.peek_user_operator() else {
            return Err(self.err(String::from("expected an operator")));
        };
        self.pos = end;
        let right = self.parse_expr(OP_RUNG + 1)?;
        Ok(Expr::UserOperator {
            name,
            left: None,
            right: Box::new(right),
        })
    }

    /// An operator's name as `CREATE` / `DROP OPERATOR` write it:
    /// `[schema.]op`, as a key.
    fn parse_operator_name(&mut self) -> Result<String, ParseError> {
        let schema = match (self.peek().clone(), self.tokens.get(self.pos + 1)) {
            (Token::Ident(s) | Token::QuotedIdent(s), Some(Token::Dot)) => {
                self.pos += 2;
                Some(s)
            }
            _ => None,
        };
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

    /// `CREATE OPERATOR`, at OPERATOR. `CLASS` and `FAMILY` stay accepted
    /// and ignored, as before.
    pub(super) fn parse_create_operator(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // OPERATOR
        if self.at_operator_class_or_family() {
            self.consume_until_statement_boundary();
            return Ok(Statement::Empty);
        }
        let name = self.parse_operator_name()?;
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(String::from("expected ( after the operator name")));
        }
        self.advance();
        let mut stmt = CreateOperatorStatement {
            name,
            left: None,
            right: None,
            function: None,
            commutator: None,
            negator: None,
        };
        loop {
            let word = match self.peek() {
                Token::Ident(s) | Token::QuotedIdent(s) => s.to_ascii_lowercase(),
                _ => return Err(self.err(String::from("expected an operator attribute"))),
            };
            self.advance();
            if matches!(self.peek(), Token::Eq) {
                self.advance();
                match word.as_str() {
                    "leftarg" => stmt.left = Some(self.parse_signature_arg()?.ty),
                    "rightarg" => stmt.right = Some(self.parse_signature_arg()?.ty),
                    "function" | "procedure" => stmt.function = Some(self.expect_routine_name()?),
                    "commutator" => stmt.commutator = Some(self.parse_operator_ref()?),
                    "negator" => stmt.negator = Some(self.parse_operator_ref()?),
                    // selectivity estimators: read, not used
                    _ => {
                        self.expect_routine_name()?;
                    }
                }
            }
            match self.peek() {
                Token::Comma => self.advance(),
                Token::RParen => {
                    self.advance();
                    break;
                }
                _ => return Err(self.err(String::from("expected , or ) in CREATE OPERATOR"))),
            };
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
            operators.push((name, left, right));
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

    fn at_operator_class_or_family(&self) -> bool {
        matches!(self.peek(), Token::Ident(s)
            if s.eq_ignore_ascii_case("class") || s.eq_ignore_ascii_case("family"))
    }
}
