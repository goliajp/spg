//! `UPDATE … SET c.f = v`: an assignment to field `f` of a composite column
//! `c`, written as `c = __field_assign(c, 'f', v)`. Several fields of one
//! column chain into one assignment. Under MySQL a first name that is the
//! target table or its alias qualifies the column instead.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, ColumnName, Expr, Literal, SrcToken};
use crate::lexer::Token;

impl Parser {
    /// `true` when a field assignment was read into `assignments`.
    pub(super) fn parse_field_assignment(
        &mut self,
        table: &str,
        alias: Option<&str>,
        assignments: &mut Vec<(String, Expr)>,
    ) -> Result<bool, ParseError> {
        let name = |t: Option<&Token>| match t {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => Some(s.clone()),
            _ => None,
        };
        let (Some(col), Some(field)) = (
            name(self.tokens.get(self.pos)),
            name(self.tokens.get(self.pos + 2)),
        ) else {
            return Ok(false);
        };
        let shaped = matches!(self.tokens.get(self.pos + 1), Some(Token::Dot))
            && matches!(self.tokens.get(self.pos + 3), Some(Token::Eq));
        // MySQL qualifies a target with its table; PostgreSQL reads it as a column's field
        let qualifier = self.mysql_dialect
            && (col.eq_ignore_ascii_case(crate::namespace::bare_of(table))
                || alias.is_some_and(|a| a.eq_ignore_ascii_case(&col)));
        if !shaped || qualifier {
            return Ok(false);
        }
        for _ in 0..4 {
            self.advance();
        }
        let value = self.parse_expr(0)?;
        let existing = assignments.iter().position(|(c, _)| c == &col);
        let base = match existing {
            Some(i) => assignments[i].1.clone(),
            None => Expr::Column(ColumnName {
                token: SrcToken::NONE,
                qualifier: None,
                name: col.clone(),
            }),
        };
        let assigned = Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: String::from("__field_assign"),
            args: alloc::vec![base, Expr::Literal(Literal::String(field)), value],
        };
        match existing {
            Some(i) => assignments[i].1 = assigned,
            None => assignments.push((col, assigned)),
        }
        Ok(true)
    }
}

/// What separates a composite column from its field in an INSERT column
/// list entry: `c.f` is kept as `c` `FIELD_SEP` `f`, which no name contains.
pub const FIELD_SEP: char = '\u{1}';

impl Parser {
    /// `c.f` in an INSERT column list, a field of composite column `c`; `None` when the
    /// entry is a plain name, or, under MySQL, `c` is the table (`t.col` names the column there;
    /// PostgreSQL reads it as a field of a column `t`).
    pub(super) fn insert_field_target(
        &mut self,
        table: &str,
    ) -> Result<Option<String>, ParseError> {
        let name = |t: Option<&Token>| match t {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => Some(s.clone()),
            _ => None,
        };
        let (Some(col), Some(field)) = (
            name(self.tokens.get(self.pos)),
            name(self.tokens.get(self.pos + 2)),
        ) else {
            return Ok(None);
        };
        let shaped = matches!(self.tokens.get(self.pos + 1), Some(Token::Dot))
            && matches!(
                self.tokens.get(self.pos + 3),
                Some(Token::Comma | Token::RParen)
            );
        let table_named = col.eq_ignore_ascii_case(crate::namespace::bare_of(table));
        if !shaped || (self.mysql_dialect && table_named) {
            return Ok(None);
        }
        for _ in 0..3 {
            self.advance();
        }
        Ok(Some(alloc::format!("{col}{FIELD_SEP}{field}")))
    }
}
