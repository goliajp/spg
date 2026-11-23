//! `WHERE CURRENT OF cursor`.

use alloc::vec;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Expr, Literal};
use crate::lexer::Token;

/// The call `CURRENT OF c` reads as, its cursor a string argument.
pub const CURRENT_OF: &str = "__current_of";

impl Parser {
    /// The condition of an UPDATE's or DELETE's WHERE.
    pub(super) fn parse_dml_condition(&mut self) -> Result<Expr, ParseError> {
        let word =
            |t: Option<&Token>, w| matches!(t, Some(Token::Ident(s)) if s.eq_ignore_ascii_case(w));
        if !word(self.tokens.get(self.pos), "current") || !word(self.tokens.get(self.pos + 1), "of")
        {
            return self.parse_expr(0);
        }
        self.advance();
        self.advance();
        let cursor = self.expect_ident_like()?;
        Ok(Expr::FunctionCall {
            syntax: CallSyntax::Sql,
            name: CURRENT_OF.into(),
            args: vec![Expr::Literal(Literal::String(cursor))],
        })
    }
}

/// The cursor a condition is `CURRENT OF`.
#[must_use]
pub fn current_of(condition: Option<&Expr>) -> Option<&str> {
    match condition? {
        Expr::FunctionCall { name, args, .. } if name == CURRENT_OF => match args.as_slice() {
            [Expr::Literal(Literal::String(cursor))] => Some(cursor),
            _ => None,
        },
        _ => None,
    }
}
