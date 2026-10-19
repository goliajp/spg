//! A view's `WITH (…)` options, and `ALTER VIEW … SET | RESET (…)`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterViewOptions, RelOption, Statement};
use crate::lexer::Token;

impl Parser {
    /// `WITH (…)` after a view's name, when there is one.
    pub(super) fn parse_view_with_options(&mut self) -> Result<Vec<RelOption>, ParseError> {
        let paren_next = matches!(self.tokens.get(self.pos + 1), Some(Token::LParen));
        if !(self.peek_is_with_kw() && paren_next) {
            return Ok(Vec::new());
        }
        self.advance();
        self.parse_rel_options(true)
    }

    /// `( name [= value] [, …] )`; a bare name is `true`. Without values,
    /// the names alone (`RESET (a, b)`).
    fn parse_rel_options(&mut self, with_values: bool) -> Result<Vec<RelOption>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!("expected ( got {:?}", self.peek())));
        }
        self.advance();
        let mut out = Vec::new();
        loop {
            let name = self.expect_ident_like()?.to_ascii_lowercase();
            let value = if with_values && matches!(self.peek(), Token::Eq) {
                self.advance();
                let v = match self.peek() {
                    Token::Ident(s) | Token::QuotedIdent(s) | Token::String(s) => s.clone(),
                    Token::Integer(n) => n.to_string(),
                    Token::Float(x) => x.to_string(),
                    Token::True => String::from("true"),
                    Token::False => String::from("false"),
                    Token::On => String::from("on"),
                    other => {
                        return Err(self.err(alloc::format!("syntax error at or near {other:?}")));
                    }
                };
                self.advance();
                v
            } else {
                String::from("true")
            };
            out.push((name, value));
            match self.peek() {
                Token::Comma => {
                    self.advance();
                }
                Token::RParen => {
                    self.advance();
                    return Ok(out);
                }
                other => {
                    return Err(self.err(alloc::format!("syntax error at or near {other:?}")));
                }
            }
        }
    }

    /// `SET (…)` or `RESET (…)` after `ALTER VIEW [IF EXISTS] name`.
    pub(super) fn parse_alter_view_options(
        &mut self,
        name: &str,
        if_exists: bool,
    ) -> Result<Option<Statement>, ParseError> {
        let paren_next = matches!(self.tokens.get(self.pos + 1), Some(Token::LParen));
        let set = self.peek_keyword_ident("set");
        if !(paren_next && (set || self.peek_keyword_ident("reset"))) {
            return Ok(None);
        }
        self.advance();
        let opts = self.parse_rel_options(set)?;
        let (set, reset) = if set {
            (opts, Vec::new())
        } else {
            (Vec::new(), opts.into_iter().map(|(n, _)| n).collect())
        };
        Ok(Some(Statement::AlterViewOptions(AlterViewOptions {
            name: String::from(name),
            if_exists,
            set,
            reset,
        })))
    }
}

impl Parser {
    /// `RENAME [COLUMN] old TO new` of a view or materialized view, which
    /// is ALTER TABLE's; `None` for anything else.
    pub(super) fn parse_view_rename_column(
        &mut self,
        kind: &crate::ast::AlterObjectKind,
        name: &str,
        if_exists: bool,
    ) -> Result<Option<Statement>, ParseError> {
        if matches!(
            kind,
            crate::ast::AlterObjectKind::Function | crate::ast::AlterObjectKind::Schema
        ) || !matches!(self.peek(), Token::Ident(k) if k.eq_ignore_ascii_case("rename"))
            || matches!(self.tokens.get(self.pos + 1), Some(Token::To))
        {
            return Ok(None);
        }
        self.advance(); // RENAME
        if matches!(self.peek(), Token::Ident(k) if k.eq_ignore_ascii_case("column")) {
            self.advance();
        }
        let old = self.expect_ident_like()?;
        if matches!(self.peek(), Token::To) {
            self.advance();
        } else {
            self.expect_keyword_ident("to")?;
        }
        let new = self.expect_ident_like()?;
        Ok(Some(Statement::AlterTable(
            crate::ast::AlterTableStatement {
                name: String::from(name),
                if_exists,
                only: false,
                targets: alloc::vec![crate::ast::AlterTableTarget::RenameColumn { old, new }],
                // any relation's column, as on PostgreSQL
                view: false,
            },
        )))
    }
}

impl Parser {
    /// `[IF EXISTS] name [, …]` of a DROP that only checks its names: the
    /// names, after an empty one for `IF EXISTS`.
    pub(super) fn drop_named_stub(&mut self, kind: crate::ast::ValidateOnlyKind) -> Statement {
        let if_exists = self.consume_if_exists();
        let mut names = Vec::new();
        if if_exists {
            names.push(String::new());
        }
        names.extend(self.take_comma_separated_names());
        self.consume_until_statement_boundary();
        Statement::ValidateOnly { kind, names }
    }
}
