//! The shape the grammar gives an index key. PostgreSQL's: a column, a call
//! or a parenthesised expression, so `CREATE INDEX i ON t (id + 1)` is a
//! syntax error at `+` and `(1 + 1)` at `1`. MySQL's: a column, a column
//! prefix `s(5)` or a parenthesised expression, so a bare `lower(s)` is an
//! error at its argument.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{Expr, Literal};
use crate::lexer::Token;

impl Parser {
    /// Where the key about to be parsed starts, when its shape is to be
    /// checked: not a parenthesised expression, nor PostgreSQL's CAST.
    pub(super) fn index_key_start(&self) -> Result<Option<usize>, ParseError> {
        let cast = !self.mysql_dialect
            && matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("cast"));
        if cast || matches!(self.peek(), Token::LParen) {
            return Ok(None);
        }
        // a keyword PostgreSQL leaves unreserved (`release`) names a column here too
        if !matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_))
            && super::unreserved_keyword_text(self.peek()).is_none()
        {
            return Err(self.err(String::from("unexpected token in an index key")));
        }
        Ok(Some(self.pos))
    }

    /// A key read from `start` of no shape the grammar gives is refused: at
    /// the token after its leading column or call, or at a MySQL call's
    /// first argument. A MySQL column prefix answers its length.
    pub(super) fn index_key_end(
        &mut self,
        start: Option<usize>,
        key: &Expr,
    ) -> Result<Option<u32>, ParseError> {
        let Some(start) = start else {
            return Ok(None);
        };
        let at = match key {
            Expr::Column(_) => return Ok(None),
            Expr::FunctionCall { name, args, .. } if self.mysql_dialect => {
                if let [Expr::Literal(Literal::Integer(n))] = args.as_slice()
                    && !name.contains('.')
                    && let Ok(n) = u32::try_from(*n)
                {
                    return Ok(Some(n));
                }
                start + 2
            }
            Expr::FunctionCall { .. } | Expr::Extract { .. } if !self.mysql_dialect => {
                return Ok(None);
            }
            _ => {
                let resume = self.pos;
                self.pos = start;
                let _ = self.parse_atom();
                core::mem::replace(&mut self.pos, resume)
            }
        };
        Err(self.err_at(at, String::from("unexpected token in an index key")))
    }
}
