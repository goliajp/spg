//! PL/pgSQL's GET DIAGNOSTICS.

use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::PlPgSqlStmtKind;
use crate::lexer::Token;

/// What GET CURRENT DIAGNOSTICS can read.
const CURRENT: [&str; 3] = ["ROW_COUNT", "PG_CONTEXT", "PG_ROUTINE_OID"];

/// What GET STACKED DIAGNOSTICS can read, inside an exception handler.
const STACKED: [&str; 10] = [
    "RETURNED_SQLSTATE",
    "COLUMN_NAME",
    "CONSTRAINT_NAME",
    "PG_DATATYPE_NAME",
    "MESSAGE_TEXT",
    "TABLE_NAME",
    "SCHEMA_NAME",
    "PG_EXCEPTION_DETAIL",
    "PG_EXCEPTION_HINT",
    "PG_EXCEPTION_CONTEXT",
];

impl Parser {
    /// `GET [CURRENT | STACKED] DIAGNOSTICS var { = | := } ITEM [, …]`, at GET
    pub(super) fn parse_plpgsql_get_diagnostics(&mut self) -> Result<PlPgSqlStmtKind, ParseError> {
        let at =
            |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let start = self.pos;
        self.advance();
        let stacked = at(self, "stacked");
        if stacked || at(self, "current") {
            self.advance();
        }
        if !at(self, "diagnostics") {
            return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        let mut items = Vec::new();
        loop {
            let var = match self.advance() {
                Token::Ident(s) | Token::QuotedIdent(s) => s,
                other => return Err(self.err(alloc::format!("syntax error at or near {other:?}"))),
            };
            if !matches!(self.advance(), Token::Eq | Token::ColonEq) {
                return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
            }
            let item = match self.advance() {
                Token::Ident(s) => s.to_ascii_uppercase(),
                other => return Err(self.err(alloc::format!("syntax error at or near {other:?}"))),
            };
            let (allowed, other, kind) = if stacked {
                (&STACKED[..], &CURRENT[..], "STACKED")
            } else {
                (&CURRENT[..], &STACKED[..], "CURRENT")
            };
            if !allowed.contains(&item.as_str()) {
                if other.contains(&item.as_str()) {
                    let msg = alloc::format!(
                        "diagnostics item {item} is not allowed in GET {kind} DIAGNOSTICS"
                    );
                    return Err(self.err_at(start, msg));
                }
                return Err(self.err(alloc::format!("syntax error at or near {item:?}")));
            }
            items.push((var, item));
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        Ok(PlPgSqlStmtKind::GetDiagnostics { stacked, items })
    }
}
