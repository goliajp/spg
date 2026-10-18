//! `GRANT … ON PARAMETER / LANGUAGE / TABLESPACE / FOREIGN DATA WRAPPER /
//! FOREIGN SERVER a, b …`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{GrantObject, GrantPriv, GrantStatement, Statement};
use crate::lexer::Token;

impl Parser {
    /// The object list and grantees after the class word `lc` (and, for
    /// FOREIGN, the words that follow it).
    pub(super) fn parse_named_object_grant(
        &mut self,
        lc: &str,
        grant: bool,
        grant_option: bool,
        privileges: Vec<GrantPriv>,
    ) -> Result<Statement, ParseError> {
        self.advance();
        let wrapper = lc == "foreign" && self.peek_keyword_ident("data");
        if wrapper {
            self.advance();
            self.expect_keyword_ident("wrapper")?;
        } else if lc == "foreign" {
            self.expect_keyword_ident("server")?;
        }
        let mut names: Vec<String> = Vec::new();
        loop {
            names.push(if lc == "parameter" {
                self.parse_set_param_name()?.to_ascii_lowercase()
            } else {
                self.expect_ident_like()?
            });
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        let object = match lc {
            "parameter" => GrantObject::Parameters(names),
            "language" => GrantObject::Languages(names),
            "tablespace" => GrantObject::Tablespaces(names),
            _ if wrapper => GrantObject::ForeignDataWrappers(names),
            _ => GrantObject::ForeignServers(names),
        };
        let (grantees, grant_option) = self.grant_tail(grant, grant_option)?;
        let g = GrantStatement {
            privileges,
            object,
            grantees,
            grant_option,
        };
        Ok(super::finish_grant(grant, g))
    }
}
