//! MySQL's `CONVERT(x USING charset)` and `CHAR(n, … USING charset)`: the
//! binary string read in that character set.

use alloc::boxed::Box;
use alloc::string::{String, ToString};

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, CastTarget, Expr};
use crate::lexer::Token;

impl Parser {
    fn at_using(&self) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("using"))
    }

    /// `inner USING charset )`, at USING; `None` elsewhere. The charset is
    /// checked against the table the introducers use.
    pub(super) fn parse_using_charset(&mut self, inner: &Expr) -> Result<Option<Expr>, ParseError> {
        if !self.at_using() {
            return Ok(None);
        }
        self.advance();
        let cs = match self.peek().clone() {
            Token::Ident(n) | Token::QuotedIdent(n) => {
                self.advance();
                n
            }
            other => {
                return Err(self.err(alloc::format!(
                    "expected a charset after USING, got {other:?}"
                )));
            }
        };
        let lc = cs.to_ascii_lowercase();
        if lc != "binary" && crate::charset::charset_default_collation(&lc).is_none() {
            return Err(self.err(alloc::format!("Unknown character set: '{cs}'")));
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after USING, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let target = if lc == "binary" {
            CastTarget::Named("binary".to_string())
        } else {
            CastTarget::Text
        };
        self.finish_postfix_casts(Expr::Cast {
            expr: Box::new(inner.clone()),
            target,
        })
        .map(Some)
    }

    /// The rest of `CHAR(n, … USING charset)`, after its `(`; `None`, with
    /// nothing read, for a call without USING.
    pub(super) fn parse_char_using(&mut self) -> Result<Option<Expr>, ParseError> {
        let mut depth = 0;
        let using = self.tokens[self.pos..].iter().find_map(|t| match t {
            Token::LParen => {
                depth += 1;
                None
            }
            Token::RParen if depth == 0 => Some(false),
            Token::RParen => {
                depth -= 1;
                None
            }
            Token::Ident(s) if depth == 0 && s.eq_ignore_ascii_case("using") => Some(true),
            _ => None,
        });
        if using != Some(true) {
            return Ok(None);
        }
        let mut args = alloc::vec![self.parse_expr(0)?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            args.push(self.parse_expr(0)?);
        }
        self.parse_using_charset(&Expr::FunctionCall {
            name: String::from("char"),
            args,
            syntax: CallSyntax::Written,
        })
    }
}
