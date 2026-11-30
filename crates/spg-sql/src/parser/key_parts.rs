//! The column list of a table-level key. MySQL lets a string column carry a
//! prefix length there, `UNIQUE (a(2), b)`, which keys the first n
//! characters; PostgreSQL has no such part.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::lexer::Token;

/// A key's columns, prefix lengths and `DESC` flags.
type KeyParts = (Vec<String>, Vec<Option<u32>>, Vec<bool>);

impl Parser {
    /// The key's columns and, under MySQL, each one's prefix length and
    /// `DESC` (each list empty when no column has one).
    pub(super) fn parse_key_part_list(&mut self, ctx: &str) -> Result<KeyParts, ParseError> {
        if !self.mysql_dialect {
            return Ok((self.parse_paren_ident_list(ctx)?, Vec::new(), Vec::new()));
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected '(' after {ctx}, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (mut columns, mut prefixes, mut descending) = (Vec::new(), Vec::new(), Vec::new());
        loop {
            columns.push(self.expect_ident_like()?);
            prefixes.push(self.key_part_prefix()?);
            descending.push(self.key_part_descending());
            match self.advance() {
                Token::Comma => {}
                Token::RParen => break,
                other => {
                    return Err(self.err(alloc::format!(
                        "expected ',' or ')' in {ctx} list, got {other:?}"
                    )));
                }
            }
        }
        if prefixes.iter().all(Option::is_none) {
            prefixes.clear();
        }
        if !descending.contains(&true) {
            descending.clear();
        }
        Ok((columns, prefixes, descending))
    }

    /// MySQL's `[INDEX | KEY] [name]` between UNIQUE and its column list.
    pub(super) fn mysql_key_name(&mut self) -> Result<Option<String>, ParseError> {
        if !self.mysql_dialect {
            return Ok(None);
        }
        if matches!(self.peek(), Token::Index)
            || matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("key") || s.eq_ignore_ascii_case("index"))
        {
            self.advance();
        }
        let named = matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_))
            && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen));
        if !named {
            return Ok(None);
        }
        Ok(Some(self.written_ident()?))
    }

    /// An `ASC` or `DESC` after a key part, consumed; whether it was `DESC`.
    pub(super) fn key_part_descending(&mut self) -> bool {
        let desc = match self.peek() {
            Token::Desc => true,
            Token::Asc => false,
            Token::Ident(s) if s.eq_ignore_ascii_case("desc") => true,
            Token::Ident(s) if s.eq_ignore_ascii_case("asc") => false,
            _ => return false,
        };
        self.advance();
        desc
    }

    fn key_part_prefix(&mut self) -> Result<Option<u32>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Ok(None);
        }
        self.advance();
        let n = match self.advance() {
            Token::Integer(n) => u32::try_from(n).ok(),
            _ => None,
        };
        let Some(n) = n else {
            return Err(self.err(String::from("expected a prefix length")));
        };
        if !matches!(self.advance(), Token::RParen) {
            return Err(self.err(String::from("expected ')' after a prefix length")));
        }
        Ok(Some(n))
    }

    /// MySQL's `CREATE FULLTEXT INDEX name ON t (cols)`, which is its
    /// `ALTER TABLE t ADD FULLTEXT KEY name (cols)`; the caller consumed
    /// CREATE and stands on FULLTEXT.
    pub(super) fn parse_create_fulltext_index(
        &mut self,
    ) -> Result<crate::ast::Statement, ParseError> {
        self.advance();
        if !matches!(self.peek(), Token::Index) {
            return Err(self.err(alloc::format!(
                "expected INDEX after FULLTEXT, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let token = crate::ast::SrcToken::at(self.pos);
        let name = self.written_ident()?;
        if !matches!(self.peek(), Token::On) {
            return Err(self.err(alloc::format!("expected ON, got {:?}", self.peek())));
        }
        self.advance();
        let (table, _) = self.expect_relation_ref()?;
        let (columns, _, _) = self.parse_key_part_list("FULLTEXT INDEX")?;
        let constraint = crate::ast::TableConstraint::FulltextIndex {
            name: Some(name),
            columns,
        };
        Ok(crate::ast::Statement::AlterTable(
            crate::ast::AlterTableStatement {
                name: table,
                if_exists: false,
                only: false,
                targets: alloc::vec![crate::ast::AlterTableTarget::AddTableConstraint {
                    constraint,
                    token
                }],
                view: false,
            },
        ))
    }
}
