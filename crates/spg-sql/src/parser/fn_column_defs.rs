//! The alias of a function call in FROM, with the column definition list
//! a function returning `record` takes: `f() AS (a int, b text)` or
//! `f() AS x(a int, b text)`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::CastTarget;
use crate::lexer::Token;

/// A FROM function's alias, its column names, and their types when the
/// list gives them, with the token the first of those starts at.
pub(super) type FnAlias = (
    Option<String>,
    Vec<String>,
    Vec<(String, CastTarget)>,
    Option<usize>,
);

impl Parser {
    /// `[AS] [alias] [( col [type], … )]` after a function call in FROM.
    pub(super) fn parse_fn_alias(&mut self) -> Result<FnAlias, ParseError> {
        // a definition list with no alias
        if matches!(self.peek(), Token::As)
            && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen))
        {
            self.advance();
            let at = self.pos + 1;
            return Ok((None, Vec::new(), self.column_defs()?, Some(at)));
        }
        let alias = self.parse_optional_alias()?;
        if alias.is_none() || !matches!(self.peek(), Token::LParen) {
            return Ok((alias, Vec::new(), Vec::new(), None));
        }
        // a name followed by more than `,` or `)` has a type
        let typed = !matches!(
            self.tokens.get(self.pos + 2),
            Some(Token::Comma | Token::RParen) | None
        );
        if typed {
            let at = self.pos + 1;
            return Ok((alias, Vec::new(), self.column_defs()?, Some(at)));
        }
        self.advance();
        let mut cols = Vec::new();
        while let Token::Ident(s) | Token::QuotedIdent(s) = self.peek().clone() {
            self.advance();
            cols.push(s);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        if matches!(self.peek(), Token::RParen) {
            self.advance();
        }
        Ok((alias, cols, Vec::new(), None))
    }

    /// `( col type [, …] )`, the `(` next.
    fn column_defs(&mut self) -> Result<Vec<(String, CastTarget)>, ParseError> {
        self.advance();
        let mut defs = Vec::new();
        loop {
            let col = self.expect_ident_like()?;
            defs.push((col, self.parse_cast_target()?));
            match self.advance() {
                Token::Comma => {}
                Token::RParen => return Ok(defs),
                other => {
                    let msg = alloc::format!(
                        "expected , or ) in a column definition list, got {other:?}"
                    );
                    return Err(self.err(msg));
                }
            }
        }
    }

    /// The alias of a function that never returns `record`, which takes
    /// no column definition list.
    pub(super) fn parse_alias_refusing_defs(
        &mut self,
    ) -> Result<(Option<String>, Vec<String>), ParseError> {
        let (alias, cols, defs, at) = self.parse_fn_alias()?;
        match at.filter(|_| !defs.is_empty()) {
            Some(at) => Err(self.err_at(
                at,
                String::from(
                    "a column definition list is only allowed for functions returning \"record\"",
                ),
            )),
            None => Ok((alias, cols)),
        }
    }
}
