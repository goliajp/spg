//! The list after `SET` in UPDATE, `ON CONFLICT DO UPDATE`, MySQL's
//! `ON DUPLICATE KEY UPDATE` and MERGE: `c = v`, `c = DEFAULT`,
//! `(c, d) = ROW(v, w)`, `(c, d) = (SELECT …)`, `c[i] = v`, `c[i:j] = v`,
//! `c.f = v` and `c[i].f = v`. Several of the last four that name one
//! column are one assignment, each made to what the one before it gave.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::row_source::each_column;
use super::{ParseError, Parser};
use crate::ast::{CallSyntax, ColumnName, Expr, Literal, SrcToken};
use crate::lexer::Token;
use crate::namespace::bare_of;

mod place;

/// The statement's target, as its columns may be qualified.
pub(super) struct SetTarget<'a> {
    pub(super) table: &'a str,
    pub(super) alias: Option<&'a str>,
    /// MySQL's `UPDATE a, b SET …`, where a qualifier says which table.
    pub(super) joined: bool,
    /// Whether other rows are in scope, `EXCLUDED`'s or a MERGE's source.
    pub(super) beside: bool,
}

impl<'a> SetTarget<'a> {
    /// The target of `ON CONFLICT` or MERGE.
    pub(super) fn of(table: &'a str, alias: Option<&'a str>) -> Self {
        Self {
            table,
            alias,
            joined: false,
            beside: true,
        }
    }

    /// What `col` is when a part of it is assigned: what the parts before
    /// gave it, where that is at the place answered, else what it was.
    fn base(&self, col: &str, so_far: &Assignments) -> (Option<usize>, Expr) {
        let part = |e: &Expr| {
            matches!(e, Expr::FunctionCall { name, .. }
                if matches!(&**name, "__field_assign" | "__array_assign" | "__array_assign_slice"))
        };
        let at = so_far.iter().position(|(c, e)| c == col && part(e));
        let name = self.alias.unwrap_or(bare_of(self.table));
        let was = || {
            Expr::Column(ColumnName {
                token: SrcToken::NONE,
                qualifier: self.beside.then(|| String::from(name)),
                name: String::from(col),
            })
        };
        (at, at.map_or_else(was, |i| so_far[i].1.clone()))
    }
}

/// What of a column an assignment names.
enum Part {
    Whole,
    Field(String),
    /// `[index]` or `[index:to]`, then `.field`.
    Element(alloc::boxed::Box<(Expr, Option<Expr>, Option<String>)>),
}

/// A column or part of one to assign, which begins at token `at`.
struct Place {
    at: usize,
    col: String,
    part: Part,
}

pub(super) type Assignments = Vec<(String, Expr)>;

fn call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: name.to_string(),
        args,
    }
}

impl Parser {
    pub(super) fn parse_assignments(
        &mut self,
        target: &SetTarget<'_>,
    ) -> Result<Assignments, ParseError> {
        let mut out = Vec::new();
        loop {
            if matches!(self.peek(), Token::LParen) && !self.mysql_dialect {
                self.parse_row_assignment(target, &mut out)?;
            } else {
                let place = self.parse_place(target)?;
                self.expect_assigned()?;
                let value = self.parse_expr_or_default()?;
                self.assign(target, place, value, &mut out)?;
            }
            if !matches!(self.peek(), Token::Comma) {
                return Ok(out);
            }
            self.advance();
        }
    }

    /// A value that may be `DEFAULT`, a marker the engine reads as the
    /// default of the column it goes into.
    pub(super) fn parse_expr_or_default(&mut self) -> Result<Expr, ParseError> {
        if !matches!(self.peek(), Token::Default) {
            return self.parse_expr(0);
        }
        self.advance();
        Ok(call("__column_default", Vec::new()))
    }

    fn expect_assigned(&mut self) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::Eq) {
            return Err(self.err(format!("expected '=' in a SET list, got {:?}", self.peek())));
        }
        self.advance();
        Ok(())
    }

    pub(super) fn parse_values_to_rparen(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut values = alloc::vec![self.parse_expr_or_default()?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            values.push(self.parse_expr_or_default()?);
        }
        self.expect_rparen()?;
        Ok(values)
    }

    /// `(c, d) = ROW(v, w)`, where a row of two or more may leave `ROW`
    /// out, and `(c, d) = (SELECT …)`, a query for each column.
    fn parse_row_assignment(
        &mut self,
        target: &SetTarget<'_>,
        out: &mut Assignments,
    ) -> Result<(), ParseError> {
        self.advance();
        let mut places = alloc::vec![self.parse_place(target)?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            places.push(self.parse_place(target)?);
        }
        self.expect_rparen()?;
        self.expect_assigned()?;
        let at = self.pos;
        let row = matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("row"))
            && matches!(self.tokens.get(at + 1), Some(Token::LParen));
        let no_row = |p: &Self, at| {
            p.err_at(
                at,
                "source for a multiple-column UPDATE item must be a sub-SELECT or ROW() expression"
                    .to_string(),
            )
        };
        if row {
            self.advance();
        } else if !matches!(self.peek(), Token::LParen) {
            self.parse_expr(0)?;
            return Err(no_row(self, at));
        }
        self.advance();
        let values: Vec<Expr> = if !row && self.subquery_ahead() {
            let q = self.parse_subquery_body()?;
            each_column(q, places.len())
        } else {
            let values = self.parse_values_to_rparen()?;
            if !row && values.len() == 1 {
                return Err(no_row(self, at + 1));
            }
            values
        };
        if values.len() != places.len() {
            return Err(self.err_at(
                at,
                "number of columns does not match number of values".to_string(),
            ));
        }
        (places.into_iter().zip(values)).try_for_each(|(p, v)| self.assign(target, p, v, out))
    }

    /// `value` given to `place`: a part's makes the whole column with that
    /// part set, one assignment with the parts before it.
    fn assign(
        &self,
        target: &SetTarget<'_>,
        place: Place,
        value: Expr,
        out: &mut Assignments,
    ) -> Result<(), ParseError> {
        let Place { at, col, part } = place;
        let named = match part {
            Part::Whole => {
                out.push((col, value));
                return Ok(());
            }
            Part::Field(_) => "a subfield",
            Part::Element(_) => "an array element",
        };
        if matches!(&value, Expr::FunctionCall { name, .. } if name == "__column_default") {
            return Err(self.err_at(at, format!("cannot set {named} to DEFAULT")));
        }
        let (existing, base) = target.base(&col, out);
        let assigned = match part {
            Part::Whole => value,
            Part::Field(f) => {
                let field = Expr::Literal(Literal::String(f));
                call("__field_assign", alloc::vec![base, field, value])
            }
            Part::Element(e) => {
                let (index, to, field) = *e;
                let (base, value) = self.element_field_value(&col, &index, field, base, value);
                match to {
                    None => call("__array_assign", alloc::vec![base, index, value]),
                    Some(to) => call("__array_assign_slice", alloc::vec![base, index, to, value]),
                }
            }
        };
        match existing {
            Some(i) => out[i].1 = assigned,
            None => out.push((col, assigned)),
        }
        Ok(())
    }
}
