//! `COLLATE` written among a column's constraints, where PostgreSQL takes
//! it as well as after the type.

use alloc::format;

use alloc::string::String;

use crate::ast::ColumnDef;
use crate::lexer::Token;
use crate::parser::{ParseError, Parser};

impl Parser {
    /// Whether a COLLATE was here, and read into `col`.
    pub(super) fn parse_constraint_collate(
        &mut self,
        col: &mut ColumnDef,
    ) -> Result<bool, ParseError> {
        if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("collate")) {
            return Ok(false);
        }
        if col.collation_explicit && !self.mysql_dialect {
            let message = String::from("multiple COLLATE clauses not allowed");
            return Err(self.err_at(self.pos, message));
        }
        self.advance();
        let name = self.parse_collation_name()?;
        col.collation = crate::ast::Collation::from_collation_name(&name);
        (col.collation_explicit, col.collation_name) = (true, Some(name));
        Ok(true)
    }

    /// The name after a COLLATE, `pg_catalog.` dropped as it names the built-ins.
    pub(super) fn parse_collation_name(&mut self) -> Result<String, ParseError> {
        let name = self.expect_ident_like()?;
        if !matches!(self.peek(), Token::Dot) {
            return Ok(name);
        }
        self.advance();
        let tail = self.expect_ident_like()?;
        Ok(if name.eq_ignore_ascii_case("pg_catalog") {
            tail
        } else {
            format!("{name}{}{tail}", crate::namespace::SEP)
        })
    }
}
