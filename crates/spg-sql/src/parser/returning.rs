//! A DML statement's `RETURNING` list.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Expr, SelectItem};
use crate::lexer::Token;

impl Parser {
    /// `RETURNING [WITH (OLD AS o, NEW AS n)] item, …` after the keyword.
    /// PostgreSQL 18 lets the two row images be renamed; a renamed one is
    /// read back as `old` / `new`, which is what the executor resolves.
    pub(super) fn parse_returning_list(&mut self) -> Result<Vec<SelectItem>, ParseError> {
        let mut renames: Vec<(String, &'static str)> = Vec::new();
        if self.peek_is_with_kw() && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen)) {
            self.advance();
            self.advance();
            loop {
                let side = match self.advance() {
                    Token::Ident(s) if s.eq_ignore_ascii_case("old") => "old",
                    Token::Ident(s) if s.eq_ignore_ascii_case("new") => "new",
                    other => return Err(self.err(format!("expected OLD or NEW, got {other:?}"))),
                };
                if !matches!(self.advance(), Token::As) {
                    return Err(self.err(String::from("expected AS")));
                }
                renames.push((self.expect_one_ident()?, side));
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
            if !matches!(self.advance(), Token::RParen) {
                return Err(self.err(String::from("expected ')'")));
            }
        }
        let mut items = Vec::new();
        loop {
            items.push(self.parse_select_item()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        let side_of = |q: &str| {
            renames
                .iter()
                .find(|(alias, _)| alias == q)
                .map(|(_, side)| String::from(*side))
        };
        for item in &mut items {
            match item {
                SelectItem::QualifiedWildcard(q) => {
                    if let Some(side) = side_of(q) {
                        *q = side;
                    }
                }
                SelectItem::Expr { expr, .. } => {
                    let _ = expr.for_each_node_mut::<()>(
                        &mut |e| {
                            if let Expr::Column(c) = e
                                && let Some(side) = c.qualifier.as_deref().and_then(side_of)
                            {
                                c.qualifier = Some(side);
                            }
                            if let Expr::Column(c) = e
                                && c.qualifier.is_none()
                                && let Some(side) = side_of(&c.name)
                            {
                                c.name = side;
                            }
                            Ok(())
                        },
                        &mut |_| Ok(()),
                    );
                }
                SelectItem::Wildcard => {}
            }
        }
        Ok(items)
    }
}
