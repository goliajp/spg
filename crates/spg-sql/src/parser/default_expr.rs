//! A column's or a domain's DEFAULT. PostgreSQL 18.6 reads a restricted
//! expression there that takes no COLLATE, so a COLLATE outside any
//! parentheses, brackets or CASE is the column's (or domain's) own clause,
//! not part of the default: `DEFAULT 'd' COLLATE "C"` declares "C".

use alloc::string::String;

use crate::ast::Expr;
use crate::lexer::Token;
use crate::parser::{ParseError, Parser};

impl Parser {
    /// The expression after DEFAULT, which the cursor is on.
    pub(super) fn parse_default_expr(&mut self) -> Result<Expr, ParseError> {
        self.advance();
        // a release before 9.2.0 kept the COLLATE in the default, and the
        // statements it logged replay as it ran them
        if self.mysql_dialect || self.older_release {
            return self.parse_expr(0);
        }
        // a MySQL or SPG spelling stays with the expression, which refuses
        // it as PostgreSQL does; as the column's own, SPG would accept it
        let foreign = |i: usize| match self.tokens.get(i + 1) {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => {
                let lc = s.to_ascii_lowercase();
                crate::charset::is_mysql_collation(&lc)
                    || matches!(lc.as_str(), "binary" | "case_insensitive" | "nocase")
            }
            _ => false,
        };
        let stop = self.top_level_collate().filter(|&i| !foreign(i));
        let outer = core::mem::replace(&mut self.collate_stop, stop);
        let parsed = self.parse_expr(0);
        self.collate_stop = outer;
        parsed
    }

    /// A domain's DEFAULT, refused when it already has one.
    pub(super) fn domain_default(&mut self, twice: bool) -> Result<Expr, ParseError> {
        if twice {
            return Err(self.err(String::from("DOMAIN DEFAULT specified twice")));
        }
        self.parse_default_expr()
    }

    /// Whether the cursor is on a COLLATE that binds to the expression
    /// before it, not one a DEFAULT leaves to its column.
    pub(super) fn collate_postfix_here(&self) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("collate"))
            && self.collate_stop != Some(self.pos)
    }

    /// The first COLLATE from the cursor on that stands outside every
    /// parenthesis, bracket and CASE, before the clause ends.
    fn top_level_collate(&self) -> Option<usize> {
        let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let mut depth = 0usize;
        for (i, t) in self.tokens.iter().enumerate().skip(self.pos) {
            match t {
                Token::LParen | Token::LBracket => depth += 1,
                _ if word(t, "case") => depth += 1,
                Token::RParen | Token::RBracket => depth = depth.checked_sub(1)?,
                _ if word(t, "end") => depth = depth.checked_sub(1)?,
                Token::Comma | Token::Semicolon | Token::Eof if depth == 0 => return None,
                _ if depth == 0 && word(t, "collate") => return Some(i),
                _ => {}
            }
        }
        None
    }
}
