//! `WITH [RECURSIVE] name [(cols)] AS [[NOT] MATERIALIZED] (…) [, …]` and the
//! statement it heads. The queries in it nest on top of these frames, so a
//! body of another kind is parsed out of line.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Cte, CteBody, Statement};
use crate::lexer::Token;

fn is_word(t: &Token, word: &str) -> bool {
    matches!(t, Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case(word))
}

/// Whether a statement that changes rows opens with `t`.
fn opens_a_change(t: &Token) -> bool {
    matches!(t, Token::Insert) || ["update", "delete", "merge"].iter().any(|w| is_word(t, w))
}

impl Parser {
    pub(super) fn parse_with_cte_then_select(&mut self) -> Result<Statement, ParseError> {
        let outer = self.ctes_in_scope.len();
        let parsed = self.parse_with_ctes_in_scope();
        self.ctes_in_scope.truncate(outer);
        parsed
    }

    /// A WITH clause and its statement, each query's name in scope from the
    /// next one on, or from its own body on when the clause is RECURSIVE.
    fn parse_with_ctes_in_scope(&mut self) -> Result<Statement, ParseError> {
        // RECURSIVE marks every query of the clause, as PG's flag is per WITH
        let recursive = is_word(self.peek(), "recursive");
        if recursive {
            self.advance();
        }
        let mut ctes = Vec::new();
        loop {
            self.parse_cte(recursive, &mut ctes)?;
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        self.parse_after_with(recursive, ctes)
    }

    /// One query of the clause, pushed on `ctes`.
    #[inline(never)]
    fn parse_cte(&mut self, recursive: bool, ctes: &mut Vec<Cte>) -> Result<(), ParseError> {
        let name = self.expect_ident_like()?;
        if recursive {
            self.ctes_in_scope.push(name.to_ascii_lowercase());
        }
        let column_overrides = self.parse_cte_columns()?;
        let materialized = self.parse_cte_as(&name)?;
        let body_start = self.pos;
        let body_tokens = if recursive {
            self.body_snapshot()
        } else {
            Vec::new()
        };
        let body = self.parse_cte_body()?;
        self.finish_cte(
            Cte {
                name,
                body,
                recursive,
                column_overrides,
                search: None,
                cycle: None,
                view: None,
                materialized,
            },
            (body_start, &body_tokens),
            ctes,
        )
    }

    /// What follows the body of `cte`, which is then checked and pushed.
    #[inline(never)]
    fn finish_cte(
        &mut self,
        mut cte: Cte,
        (body_start, body_tokens): (usize, &[Token]),
        ctes: &mut Vec<Cte>,
    ) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!(
                "expected ')' after CTE body, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        // SEARCH and CYCLE become body columns the engine fills
        cte.search = self.parse_cte_search_clause()?;
        cte.cycle = self.parse_cte_cycle_clause()?;
        self.validate_recursive_cte(&cte, body_start, body_tokens)?;
        self.desugar_cte_search_cycle(&mut cte)?;
        if !cte.recursive {
            self.ctes_in_scope.push(cte.name.to_ascii_lowercase());
        }
        ctes.push(cte);
        Ok(())
    }

    /// The optional `(a, b, …)` naming the query's columns.
    fn parse_cte_columns(&mut self) -> Result<Vec<String>, ParseError> {
        let mut names = Vec::new();
        if !matches!(self.peek(), Token::LParen) {
            return Ok(names);
        }
        self.advance();
        loop {
            names.push(self.expect_ident_like()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!(
                "expected ')' to close CTE column list, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(names)
    }

    /// `AS [[NOT] MATERIALIZED] (`, the word deciding whether the query may
    /// read the body in place.
    fn parse_cte_as(&mut self, name: &str) -> Result<Option<bool>, ParseError> {
        if !matches!(self.peek(), Token::As) {
            return Err(self.err(format!(
                "expected AS after CTE name {name:?}, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let not = matches!(self.peek(), Token::Not);
        if not {
            self.advance();
        }
        let materialized = is_word(self.peek(), "materialized");
        if materialized {
            self.advance();
        } else if not {
            return Err(self.err(format!(
                "expected MATERIALIZED after AS NOT, got {:?}",
                self.peek()
            )));
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(format!(
                "expected '(' after AS in WITH clause, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(materialized.then_some(!not))
    }

    /// A query's body: a SELECT, or what [`Self::parse_other_cte_body`] takes.
    #[inline(never)]
    fn parse_cte_body(&mut self) -> Result<CteBody, ParseError> {
        if !matches!(self.peek(), Token::Select) {
            return self.parse_other_cte_body();
        }
        let outer = core::mem::replace(&mut self.written_aliases, true);
        let inner = self.parse_select_stmt();
        self.written_aliases = outer;
        let Statement::Select(s) = inner? else {
            unreachable!("parse_select_stmt returns Select");
        };
        Ok(CteBody::Select(s))
    }

    /// `TABLE t`, VALUES, a change of rows with its RETURNING, or another
    /// WITH, whose queries the nested statement keeps.
    #[inline(never)]
    fn parse_other_cte_body(&mut self) -> Result<CteBody, ParseError> {
        let table = matches!(self.peek(), Token::Table)
            && matches!(
                self.tokens.get(self.pos + 1),
                Some(Token::Ident(_) | Token::QuotedIdent(_))
            );
        if table {
            let mut head = self.parse_table_shorthand()?;
            self.parse_setop_chain_into(&mut head)?;
            self.parse_select_tail_into(&mut head)?;
            return Ok(CteBody::Select(head));
        }
        if matches!(self.peek(), Token::Values) {
            self.advance();
            let mut head = self.parse_values_rows_body()?;
            // `VALUES (1) UNION ALL SELECT n + 1 FROM t …`
            self.parse_setop_chain_into(&mut head)?;
            return Ok(CteBody::Select(head));
        }
        let inner = if opens_a_change(self.peek()) {
            self.parse_one_statement()?
        } else if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("with")) {
            self.advance();
            self.parse_with_cte_then_select()?
        } else {
            let got = format!("{:?}", self.peek());
            return Err(self.not_a_cte_body(&got));
        };
        Ok(match inner {
            Statement::Select(s) => CteBody::Select(s),
            Statement::Insert(s) => CteBody::Insert(Box::new(s)),
            Statement::Update(s) => CteBody::Update(Box::new(s)),
            Statement::Delete(s) => CteBody::Delete(Box::new(s)),
            Statement::Merge(s) => CteBody::Merge(Box::new(s)),
            other => return Err(self.not_a_cte_body(&format!("{other:?}"))),
        })
    }

    fn not_a_cte_body(&self, got: &str) -> ParseError {
        self.err(format!(
            "WITH body must be SELECT / INSERT / UPDATE / DELETE / MERGE, got {got}"
        ))
    }

    /// The statement the clause heads, given its queries.
    #[inline(never)]
    fn parse_after_with(
        &mut self,
        recursive: bool,
        ctes: Vec<Cte>,
    ) -> Result<Statement, ParseError> {
        if recursive && is_word(self.peek(), "merge") {
            return Err(self.err(String::from(
                "WITH RECURSIVE is not supported for MERGE statement",
            )));
        }
        let mut stmt = if matches!(self.peek(), Token::Select | Token::Table) {
            self.parse_select_stmt()?
        } else if opens_a_change(self.peek()) {
            self.parse_one_statement()?
        } else {
            return Err(self.err(format!(
                "expected SELECT / INSERT / UPDATE / DELETE / MERGE after WITH clause, got {:?}",
                self.peek()
            )));
        };
        match &mut stmt {
            Statement::Select(s) => s.ctes = ctes,
            Statement::Insert(s) => s.ctes = ctes,
            Statement::Update(s) => s.ctes = ctes,
            Statement::Delete(s) => s.ctes = ctes,
            Statement::Merge(s) => s.ctes = ctes,
            _ => {
                return Err(self.err(String::from(
                    "expected a query or a change of rows after WITH",
                )));
            }
        }
        Ok(stmt)
    }
}
