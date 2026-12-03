//! What an INSERT and a MERGE's INSERT share after their column list, and
//! the one row a MERGE's gives.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Expr, Overriding};
use crate::lexer::Token;

impl Parser {
    /// The `)` of MySQL's `INSERT INTO t () VALUES ()`, which names no
    /// column and gives no value: a row of defaults.
    pub(super) fn mysql_empty_parens(&mut self) -> bool {
        let empty = self.mysql_dialect && matches!(self.peek(), Token::RParen);
        if empty {
            self.advance();
        }
        empty
    }

    /// `OVERRIDING {SYSTEM | USER} VALUE`, where there is one.
    pub(super) fn parse_overriding(&mut self) -> Result<Overriding, ParseError> {
        let word =
            |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w));
        if !word(self, "overriding") {
            return Ok(Overriding::None);
        }
        self.advance();
        let which = match () {
            () if word(self, "system") => Overriding::System,
            () if word(self, "user") => Overriding::User,
            () => {
                return Err(self.err(format!(
                    "expected SYSTEM or USER after OVERRIDING, got {:?}",
                    self.peek()
                )));
            }
        };
        self.advance();
        if !word(self, "value") {
            return Err(self.err(format!(
                "expected VALUE after OVERRIDING, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(which)
    }

    /// The row a MERGE inserts: `VALUES (…)`, or none for `DEFAULT VALUES`.
    pub(super) fn parse_merge_values(
        &mut self,
        columns: &[String],
        overriding: bool,
    ) -> Result<Vec<Expr>, ParseError> {
        let defaults = matches!(self.peek(), Token::Default) && columns.is_empty();
        if defaults {
            self.advance();
        }
        let at = self.pos;
        if !matches!(self.peek(), Token::Values) {
            return Err(self.err(format!(
                "expected VALUES in MERGE INSERT, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        if defaults {
            return Ok(Vec::new());
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(format!(
                "expected '(' after VALUES in MERGE INSERT, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (mut values, mut starts) = (Vec::new(), Vec::new());
        loop {
            starts.push(self.pos);
            values.push(self.parse_expr_or_default()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        self.expect_rparen()?;
        // without a list, the count is the table's to check
        if columns.is_empty() || columns.len() == values.len() {
            return Ok(values);
        }
        if let Some(&extra) = starts.get(columns.len()) {
            let msg = "INSERT has more expressions than target columns";
            return Err(self.err_at(extra, String::from(msg)));
        }
        // each listed column is one word: `( c , d ) [OVERRIDING … VALUE] VALUES`
        let open = at - 1 - 3 * usize::from(overriding) - 2 * columns.len();
        let msg = "INSERT has more target columns than expressions";
        Err(self.err_at(open + 1 + 2 * values.len(), String::from(msg)))
    }
}
