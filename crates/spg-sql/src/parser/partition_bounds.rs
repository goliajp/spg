//! A partition's bound, after `PARTITION OF parent` or `ATTACH PARTITION
//! child`: `DEFAULT`, or `FOR VALUES` with `FROM (…) TO (…)`, `IN (…)` or
//! `WITH (MODULUS m, REMAINDER r)`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Expr, PartitionOfBoundsAst, PartitionOfSpec, SrcToken};
use crate::lexer::Token;

impl Parser {
    /// After `PARTITION OF`: the parent, then its bound.
    pub(super) fn parse_partition_of_tail(&mut self) -> Result<PartitionOfSpec, ParseError> {
        let parent_name = self.expect_relation_name()?;
        // the child takes the parent's columns
        if matches!(self.peek(), Token::LParen) {
            return Err(self.err(String::from(
                "CREATE TABLE … PARTITION OF parent: explicit column list not supported; \
                 the child inherits its columns from the parent",
            )));
        }
        let bounds = self.parse_partition_bounds_tail()?;
        Ok(PartitionOfSpec {
            parent_name,
            bounds,
        })
    }

    pub(super) fn parse_partition_bounds_tail(
        &mut self,
    ) -> Result<PartitionOfBoundsAst, ParseError> {
        if matches!(self.peek(), Token::Default) {
            let at = SrcToken::at(self.pos);
            self.advance();
            return Ok(PartitionOfBoundsAst::Default { at });
        }
        if !matches!(self.peek(), Token::For) {
            return Err(self.err(format!(
                "expected FOR VALUES or DEFAULT, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        if !matches!(self.peek(), Token::Values) {
            return Err(self.err(format!("expected VALUES after FOR, got {:?}", self.peek())));
        }
        self.advance();
        let at = SrcToken::at(self.pos);
        match self.peek() {
            Token::Ident(s) if s.eq_ignore_ascii_case("with") => {
                self.advance();
                self.parse_hash_bound(at)
            }
            Token::From => {
                self.advance();
                let lower = self.parse_range_bound_list()?;
                if !matches!(self.peek(), Token::To) {
                    return Err(self.err(format!("expected TO, got {:?}", self.peek())));
                }
                self.advance();
                let upper = self.parse_range_bound_list()?;
                Ok(PartitionOfBoundsAst::Range { lower, upper, at })
            }
            Token::In => {
                self.advance();
                self.expect_open_paren()?;
                let mut values = Vec::new();
                loop {
                    let value_at = SrcToken::at(self.pos);
                    values.push((self.parse_expr(0)?, value_at));
                    if !self.list_continues()? {
                        break;
                    }
                }
                Ok(PartitionOfBoundsAst::List { values, at })
            }
            other => Err(self.err(format!("expected FROM, IN or WITH, got {other:?}"))),
        }
    }

    fn expect_open_paren(&mut self) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(format!("expected '(', got {:?}", self.peek())));
        }
        self.advance();
        Ok(())
    }

    /// After an item: `,` continues the list, `)` closes it.
    fn list_continues(&mut self) -> Result<bool, ParseError> {
        let more = match self.peek() {
            Token::Comma => true,
            Token::RParen => false,
            other => return Err(self.err(format!("expected ',' or ')', got {other:?}"))),
        };
        self.advance();
        Ok(more)
    }

    /// `(MODULUS m, REMAINDER r)`, in either order, each once.
    fn parse_hash_bound(&mut self, at: SrcToken) -> Result<PartitionOfBoundsAst, ParseError> {
        self.expect_open_paren()?;
        let (mut modulus, mut remainder): (Option<u32>, Option<u32>) = (None, None);
        loop {
            let key_at = self.pos;
            let key = self.expect_ident_like()?;
            let n = match self.peek().clone() {
                Token::Integer(v) if u32::try_from(v).is_ok() => {
                    self.advance();
                    v as u32
                }
                other => return Err(self.err(format!("expected an integer, got {other:?}"))),
            };
            let slot = match key.to_ascii_lowercase().as_str() {
                "modulus" => &mut modulus,
                "remainder" => &mut remainder,
                other => {
                    return Err(self.err_at(
                        key_at,
                        format!("unrecognized hash partition bound specification \"{other}\""),
                    ));
                }
            };
            if slot.replace(n).is_some() {
                return Err(self.err_at(
                    key_at,
                    format!(
                        "{} for hash partition provided more than once",
                        key.to_ascii_lowercase()
                    ),
                ));
            }
            if !self.list_continues()? {
                break;
            }
        }
        let missing = |what: &str| {
            let message = format!("{what} for hash partition must be specified");
            self.err_at(at.index().unwrap_or(self.pos), message)
        };
        let modulus = modulus.ok_or_else(|| missing("modulus"))?;
        let remainder = remainder.ok_or_else(|| missing("remainder"))?;
        Ok(PartitionOfBoundsAst::Hash {
            modulus,
            remainder,
            at,
        })
    }

    /// `( v [, v …] )`, each value with the token it starts at; `MINVALUE`
    /// and `MAXVALUE` become argument-less calls of those names.
    fn parse_range_bound_list(&mut self) -> Result<Vec<(Expr, SrcToken)>, ParseError> {
        self.expect_open_paren()?;
        let mut out = Vec::new();
        loop {
            let at = SrcToken::at(self.pos);
            let expr = match self.peek() {
                Token::Ident(s) | Token::QuotedIdent(s)
                    if s.eq_ignore_ascii_case("minvalue") || s.eq_ignore_ascii_case("maxvalue") =>
                {
                    let name = s.to_ascii_uppercase();
                    self.advance();
                    Expr::FunctionCall {
                        syntax: CallSyntax::Written,
                        name,
                        args: Vec::new(),
                    }
                }
                _ => self.parse_expr(0)?,
            };
            out.push((expr, at));
            if !self.list_continues()? {
                break;
            }
        }
        Ok(out)
    }
}
