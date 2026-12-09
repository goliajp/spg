//! The DECLARE section of a PL/pgSQL block.

use alloc::string::String;
use alloc::vec::Vec;

use super::plpgsql_cursor::CursorVar;
use super::{ParseError, Parser, map_type_ident_to_column_type_name};
use crate::ast::{FunctionArgType, PlPgSqlDeclare};
use crate::lexer::Token;

impl Parser {
    /// A body's `DECLARE` section up to BEGIN, `DECLARE` consumed.
    pub(super) fn parse_plpgsql_declare_block(
        &mut self,
    ) -> Result<Vec<PlPgSqlDeclare>, ParseError> {
        let mut out: Vec<PlPgSqlDeclare> = Vec::new();
        loop {
            if matches!(self.peek(), Token::Begin) {
                return Ok(out);
            }
            let line = self.line_of_token(self.pos);
            let name = self.expect_plpgsql_ident()?;
            let constant =
                matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("constant"));
            if constant {
                self.advance();
            }
            // no type (`x := …`) or `t.col%TYPE`: the local takes the type
            // of the value it is given; `t%ROWTYPE` is the table's row type
            let mut bound = None;
            let ty = if self.at_cursor_decl() {
                let decl = self.parse_cursor_decl()?;
                let ty = FunctionArgType::Raw(alloc::format!("{decl}"));
                bound = Some(decl);
                ty
            } else if matches!(self.peek(), Token::ColonEq | Token::Eq) {
                // Sentinel: `FunctionArgType::Raw("_infer_")` tells the
                // downstream declaration walker to type the local by
                // the runtime type of the default expression.
                FunctionArgType::Raw("_infer_".into())
            } else {
                let schema = match (self.peek(), self.tokens.get(self.pos + 1)) {
                    (Token::Ident(s) | Token::QuotedIdent(s), Some(Token::Dot)) => Some(s.clone()),
                    _ => None,
                };
                let ty_token = self.expect_ident_like()?;
                let mut named = ty_token.clone();
                if matches!(self.peek(), Token::Dot) {
                    self.advance();
                    named = alloc::format!("{named}.{}", self.expect_ident_like()?);
                }
                if matches!(self.peek(), Token::Percent) {
                    self.advance();
                    let kw = self.expect_ident_like()?;
                    if kw.eq_ignore_ascii_case("rowtype") {
                        FunctionArgType::Raw(alloc::format!("{named}%ROWTYPE"))
                    } else {
                        FunctionArgType::Raw("_infer_".into())
                    }
                } else {
                    // `double precision`, `time with time zone`: a name PG
                    // spells in several words reads on to its last
                    let mut ty_token = ty_token;
                    while let Token::Ident(w) = self.peek() {
                        let next = w.to_ascii_lowercase();
                        let longer = alloc::format!("{} {next}", ty_token.to_ascii_lowercase());
                        let goes_on =
                            |p: &&str| *p == longer || p.starts_with(&alloc::format!("{longer} "));
                        if !super::MULTIWORD_TYPES.iter().any(goes_on) {
                            break;
                        }
                        self.advance();
                        ty_token = longer;
                    }
                    // a type of another schema than pg_catalog keeps its schema
                    if let Some(s) = schema.filter(|s| !s.eq_ignore_ascii_case("pg_catalog")) {
                        ty_token = alloc::format!("{s}.{ty_token}");
                    }
                    // `numeric(10,2)`, `int[]`
                    let modifier = self.take_type_modifier();
                    let dims = self.consume_array_suffix();
                    match map_type_ident_to_column_type_name(&ty_token) {
                        Some(t) if modifier.is_empty() && dims.is_empty() => {
                            FunctionArgType::Typed(t)
                        }
                        _ => FunctionArgType::Raw(alloc::format!("{ty_token}{modifier}{dims}")),
                    }
                }
            };
            let collation = if matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("collate"))
            {
                self.advance();
                Some(self.declared_collation_name()?)
            } else {
                None
            };
            let not_at = self.pos;
            let not_null = matches!(self.peek(), Token::Not)
                && matches!(self.tokens.get(self.pos + 1), Some(Token::Null));
            if not_null {
                self.pos += 2;
            }
            // `:=`, `=` and DEFAULT all give the initial value
            let (default, default_text) = match self.peek() {
                Token::ColonEq | Token::Eq | Token::Default => {
                    self.advance();
                    let at = self.pos;
                    let e = self.parse_expr(0)?;
                    (Some(e), self.body_span(at, self.pos))
                }
                _ => (None, None),
            };
            if not_null && default.is_none() {
                let msg = alloc::format!(
                    "variable \"{name}\" must have a default value, since it's declared NOT NULL"
                );
                return Err(self.err_at(not_at, msg));
            }
            // Mandatory `;` between declarations.
            if !matches!(self.peek(), Token::Semicolon) {
                return Err(self.err(alloc::format!(
                    "expected ; after DECLARE entry for {name:?}, got {:?}",
                    self.peek()
                )));
            }
            self.advance();
            let var = match (bound, &ty) {
                (Some(decl), _) => CursorVar::Bound(alloc::boxed::Box::new(decl)),
                (None, FunctionArgType::Raw(t))
                    if t == "_infer_" || t.eq_ignore_ascii_case("refcursor") =>
                {
                    CursorVar::Refcursor
                }
                (None, FunctionArgType::Raw(t))
                    if t.eq_ignore_ascii_case("record") || t.ends_with("%ROWTYPE") =>
                {
                    CursorVar::Record
                }
                _ => CursorVar::Other,
            };
            self.plpgsql_vars.push((name.clone(), var));
            out.push(PlPgSqlDeclare {
                name,
                ty,
                default,
                constant,
                not_null,
                collation,
                line,
                default_text,
            });
        }
    }

    /// The collation a declaration names, its schema kept unless it is
    /// `pg_catalog`, which names the built-ins.
    fn declared_collation_name(&mut self) -> Result<String, ParseError> {
        let schema = match (self.peek(), self.tokens.get(self.pos + 1)) {
            (Token::Ident(s) | Token::QuotedIdent(s), Some(Token::Dot)) => Some(s.clone()),
            _ => None,
        };
        let name = self.expect_ident_like()?;
        Ok(match schema {
            Some(s) if s != "pg_catalog" => {
                alloc::format!("{s}{}{name}", crate::namespace::SEP)
            }
            _ => name,
        })
    }
}
