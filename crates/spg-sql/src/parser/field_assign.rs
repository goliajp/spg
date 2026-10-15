//! `UPDATE … SET c.f = v`: an assignment to field `f` of a composite column
//! `c`, written as `c = __field_assign(c, 'f', v)`. Several fields of one
//! column chain into one assignment. A first name that is the target table
//! or its alias qualifies the column instead, as before.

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
        let qualifier = col.eq_ignore_ascii_case(crate::namespace::bare_of(table))
            || alias.is_some_and(|a| a.eq_ignore_ascii_case(&col));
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
