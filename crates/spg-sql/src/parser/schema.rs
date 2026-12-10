//! `CREATE SCHEMA`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CastTarget, CreateSchemaElement, CreateSchemaStatement, Statement};
use crate::lexer::Token;

impl Parser {
    /// `[IF NOT EXISTS] [name] [AUTHORIZATION role]`, after the keyword; one
    /// of the two must be there.
    pub(super) fn parse_create_schema_after_keyword(&mut self) -> Result<Statement, ParseError> {
        let if_not_exists = self.parse_if_not_exists();
        let is_authorization =
            |t: &Token| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case("authorization"));
        let name = if is_authorization(self.peek()) {
            None
        } else {
            Some(self.expect_ident_like()?)
        };
        let authorization = if is_authorization(self.peek()) {
            self.advance();
            Some(self.parse_role_spec()?)
        } else {
            None
        };
        if name.is_none() && authorization.is_none() {
            return Err(self.err(String::from("syntax error: expected a schema name")));
        }
        if !self.mysql_dialect && if_not_exists && self.starts_schema_element() {
            return Err(self.err(String::from(
                "CREATE SCHEMA IF NOT EXISTS cannot include schema elements",
            )));
        }
        let elements = if self.mysql_dialect || authorization.is_some() {
            Vec::new()
        } else {
            self.parse_schema_elements()?
        };
        Ok(Statement::CreateSchema(CreateSchemaStatement {
            name,
            authorization,
            if_not_exists,
            elements,
        }))
    }

    fn parse_schema_elements(&mut self) -> Result<Vec<CreateSchemaElement>, ParseError> {
        let mut elements = Vec::new();
        while self.starts_schema_element() {
            let start = self.pos;
            let element = match self.parse_create_stmt()? {
                Statement::CreateTable(table) => CreateSchemaElement::Table(Box::new(table)),
                Statement::CreateView(view)
                    if view.options.is_empty()
                        && view.check_option.is_none()
                        && !view.if_not_exists =>
                {
                    CreateSchemaElement::View(Box::new(view))
                }
                Statement::CreateIndex(index) => CreateSchemaElement::Index(Box::new(index)),
                _ => {
                    return Err(
                        self.err_at(start, String::from("unsupported CREATE SCHEMA declaration"))
                    );
                }
            };
            elements.push(element);
        }
        Ok(elements)
    }

    fn starts_schema_element(&self) -> bool {
        if !matches!(self.peek(), Token::Create) {
            return false;
        }
        let next = self.tokens.get(self.pos + 1);
        if matches!(next, Some(Token::Table | Token::Index))
            || Self::tokens_match_ident_ci(next, "view")
        {
            return true;
        }
        let kind = self.tokens.get(self.pos + 2);
        (matches!(kind, Some(Token::Table)) && Self::tokens_match_ident_ci(next, "unlogged"))
            || (matches!(kind, Some(Token::Table)) || Self::tokens_match_ident_ci(kind, "view"))
                && ["temporary", "temp"]
                    .iter()
                    .any(|modifier| Self::tokens_match_ident_ci(next, modifier))
    }

    /// `[]` or `[n]` after an array's element type: the size is ignored, the dimension counted.
    pub(super) fn array_bound(&mut self) -> Result<(), ParseError> {
        self.array_ndims = self.array_ndims.saturating_add(1);
        self.advance();
        if matches!(self.peek(), Token::Integer(_)) {
            self.advance();
        }
        if !matches!(self.peek(), Token::RBracket) {
            return Err(self.err(alloc::format!("expected `]`, got {:?}", self.peek())));
        }
        self.advance();
        Ok(())
    }

    /// A cast target, schema-qualified or not. `pg_catalog.X` is the
    /// built-in X (pg_dump qualifies every cast: `::pg_catalog.regproc`);
    /// a built-in otherwise matches on its bare name, as does `public.X`.
    /// Another schema is kept — `'a'::fs.e` names fs's type and no other;
    /// it was read as a field `e` of a cast to a type called `fs`. A bare
    /// name a user type shadows on the search path is read in its schema.
    pub(super) fn parse_cast_target(&mut self) -> Result<CastTarget, ParseError> {
        let at = self.pos;
        let qualified = !self.mysql_dialect
            && matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_))
            && matches!(self.tokens.get(self.pos + 1), Some(Token::Dot))
            && matches!(
                self.tokens.get(self.pos + 2),
                Some(Token::Ident(_) | Token::QuotedIdent(_) | Token::Interval)
            );
        let schema = if qualified {
            let schema = self.expect_one_ident()?;
            self.advance();
            Some(schema)
        } else {
            self.shadowing_schema()
        };
        let bare = match self.peek() {
            Token::Ident(s) | Token::QuotedIdent(s) => Some(s.clone()),
            // `interval` is a keyword, and `pg_catalog.interval` the type
            Token::Interval => Some(String::from("interval")),
            _ => None,
        };
        let not_keyword = match self.peek() {
            Token::QuotedIdent(s) => s == "interval",
            Token::Interval => schema.as_deref() == Some("pg_catalog"),
            _ => false,
        };
        if not_keyword && !self.mysql_dialect && !self.older_release {
            match self.generic_interval_typmod(at)? {
                Some(t) if t.is_some() => return Ok(CastTarget::Named(t.type_name())),
                Some(_) => return Ok(CastTarget::Interval),
                None => {}
            }
        }
        self.timestamp_over = None;
        let target = self.parse_cast_target_bare()?;
        self.note_precision_over();
        let mut target = self.normalize_timestamp_cast(target, bare.as_deref(), schema.as_deref());
        while matches!(self.peek(), Token::LBracket) {
            let width = match (self.tokens.get(self.pos + 1), self.tokens.get(self.pos + 2)) {
                (Some(Token::RBracket), _) => 2,
                (Some(Token::Integer(_)), Some(Token::RBracket)) => 3,
                _ => break,
            };
            if !is_array(&target) {
                let Some(array) = array_of_target(&target) else {
                    break;
                };
                target = array;
            }
            for _ in 0..width {
                self.advance();
            }
        }
        Ok(match (schema, target) {
            // `pg_catalog."int"` names a type pg_catalog does not have
            (Some(s), CastTarget::Named(n))
                if s.eq_ignore_ascii_case("pg_catalog")
                    && crate::keywords::is_quoted_only_cast_name(&n)
                    && !crate::keywords::is_catalog_cast_name(&n) =>
            {
                CastTarget::Named(alloc::format!("{s}{}{n}", crate::namespace::SEP))
            }
            // `pg_catalog."timestamp"` is the built-in, whatever the path holds
            (Some(s), CastTarget::Named(n))
                if s.eq_ignore_ascii_case("pg_catalog")
                    && crate::keywords::is_catalog_cast_name(&n) =>
            {
                match n.as_str() {
                    "timestamp" => CastTarget::Timestamp,
                    "interval" => CastTarget::Interval,
                    _ => CastTarget::Json,
                }
            }
            (Some(s), target) if s.eq_ignore_ascii_case("pg_catalog") => target,
            // an extension's type is the built-in (`halfvec`, `vector(3)`)
            (Some(_), CastTarget::Named(n))
                if bare
                    .as_deref()
                    .is_some_and(crate::namespace::is_extension_type) =>
            {
                CastTarget::Named(n)
            }
            // a written `public` is kept too: it names public's type even
            // where the search path reaches another of the same name
            (Some(s), CastTarget::Named(n)) => {
                // `"char"` is a user type's name here, not the 1-byte built-in's
                let n = match n.strip_prefix("char1") {
                    Some(rest) if bare.as_deref() == Some("char") => alloc::format!("char{rest}"),
                    _ => n,
                };
                CastTarget::Named(alloc::format!("{s}{}{n}", crate::namespace::SEP))
            }
            // a built-in's name in another schema names that schema's type
            (Some(s), target)
                if bare
                    .as_deref()
                    .is_some_and(|b| !crate::namespace::is_extension_type(b)) =>
            {
                let b = bare.unwrap_or_default().to_ascii_lowercase();
                let array = if alloc::format!("{target}").ends_with("[]") {
                    "_array"
                } else {
                    ""
                };
                CastTarget::Named(alloc::format!("{s}{}{b}{array}", crate::namespace::SEP))
            }
            (_, target) => target,
        })
    }
}

pub(super) fn is_array(t: &CastTarget) -> bool {
    match t {
        CastTarget::TextArray | CastTarget::IntArray | CastTarget::BigIntArray => true,
        CastTarget::Named(n) => n.ends_with("_array"),
        _ => false,
    }
}

/// The array type of the scalar cast target `t`.
fn array_of_target(t: &CastTarget) -> Option<CastTarget> {
    match t {
        CastTarget::Int => Some(CastTarget::IntArray),
        CastTarget::BigInt => Some(CastTarget::BigIntArray),
        CastTarget::Text => Some(CastTarget::TextArray),
        other => super::array_of(other),
    }
}
