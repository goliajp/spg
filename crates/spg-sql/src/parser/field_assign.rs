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

/// What separates an array column from a constant subscript in an INSERT
/// column list entry: `d[3]` is kept as `d` `SUBSCRIPT_SEP` `3`, and
/// `d[1].a` as `d` `SUBSCRIPT_SEP` `1` `FIELD_SEP` `a`.
pub const SUBSCRIPT_SEP: char = '\u{2}';

impl Parser {
    /// `c.f` in an INSERT column list, a field of composite column `c`; `None` when the
    /// entry is a plain name, or, under MySQL, `c` is the table (`t.col` names the column there;
    /// PostgreSQL reads it as a field of a column `t`).
    pub(super) fn insert_field_target(
        &mut self,
        table: &str,
    ) -> Result<Option<String>, ParseError> {
        if let Some(target) = self.insert_subscript_target() {
            return Ok(Some(target));
        }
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

impl Parser {
    /// `d[n]` or `d[n].f` in an INSERT column list, `n` a constant integer.
    fn insert_subscript_target(&mut self) -> Option<String> {
        let at = |n: usize| self.tokens.get(self.pos + n);
        let Some(Token::Ident(col) | Token::QuotedIdent(col)) = at(0) else {
            return None;
        };
        if !matches!(at(1), Some(Token::LBracket)) {
            return None;
        }
        let (n, next) = match (at(2), at(3)) {
            (Some(Token::Integer(n)), _) => (*n, 3),
            (Some(Token::Minus), Some(Token::Integer(n))) => (-*n, 4),
            _ => return None,
        };
        if !matches!(at(next), Some(Token::RBracket)) {
            return None;
        }
        let mut target = alloc::format!("{col}{SUBSCRIPT_SEP}{n}");
        let len = match (at(next + 1), at(next + 2), at(next + 3)) {
            (Some(Token::Comma | Token::RParen), _, _) => next + 1,
            (
                Some(Token::Dot),
                Some(Token::Ident(f) | Token::QuotedIdent(f)),
                Some(Token::Comma | Token::RParen),
            ) => {
                target = alloc::format!("{target}{FIELD_SEP}{f}");
                next + 3
            }
            _ => return None,
        };
        for _ in 0..len {
            self.advance();
        }
        Some(target)
    }
}

impl Parser {
    /// `.f` after `SET d[i]`: the field of the element it assigns.
    pub(super) fn subscript_field_target(&mut self) -> Option<String> {
        let (Some(Token::Dot), Some(Token::Ident(f) | Token::QuotedIdent(f))) =
            (self.tokens.get(self.pos), self.tokens.get(self.pos + 1))
        else {
            return None;
        };
        let f = f.clone();
        self.advance();
        self.advance();
        Some(f)
    }

    /// The base and value `SET d[i].f = v` assigns at `d[i]` given the
    /// assignment so far `base`: that element with field `f` set, starting
    /// from the element (which the engine types by the column), or from the
    /// fields an earlier `d[i].g` of the same element already set.
    pub(super) fn element_field_value(
        &self,
        col: &str,
        index: &Expr,
        field: Option<String>,
        base: Expr,
        value: Expr,
    ) -> (Expr, Expr) {
        let Some(f) = field else {
            return (base, value);
        };
        let field_assign = |element: Expr| Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: String::from("__field_assign"),
            args: alloc::vec![
                element,
                Expr::Literal(Literal::String(f.clone())),
                value.clone()
            ],
        };
        // the same element's earlier field, whose rebuilt element this one continues
        if let Expr::FunctionCall { name, args, .. } = &base
            && name == "__array_assign"
            && let [inner_base, at, element] = args.as_slice()
            && at == index
            && matches!(element, Expr::FunctionCall { name, .. } if name == "__field_assign")
        {
            return (inner_base.clone(), field_assign(element.clone()));
        }
        let element = Expr::ArraySubscript {
            target: alloc::boxed::Box::new(Expr::Column(ColumnName {
                token: SrcToken::NONE,
                qualifier: None,
                name: String::from(col),
            })),
            index: alloc::boxed::Box::new(index.clone()),
        };
        (base, field_assign(element))
    }
}
