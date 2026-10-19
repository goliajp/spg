//! `GRANT … ON LARGE OBJECT n [, …]` and `ALTER LARGE OBJECT n OWNER TO r`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, GrantObject, Statement};
use crate::lexer::Token;

impl Parser {
    /// `GRANT … ON LARGE OBJECT n, m TO …`, from the word `LARGE`.
    pub(super) fn parse_large_object_grant(
        &mut self,
        grant: bool,
        grant_option: bool,
        privileges: alloc::vec::Vec<crate::ast::GrantPriv>,
    ) -> Result<Statement, ParseError> {
        self.advance();
        self.expect_keyword_ident("object")?;
        let mut oids = alloc::vec![self.large_object_oid()?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            oids.push(self.large_object_oid()?);
        }
        let (grantees, grant_option) = self.grant_tail(grant, grant_option)?;
        let g = crate::ast::GrantStatement {
            privileges,
            object: GrantObject::LargeObjects(oids),
            grantees,
            grant_option,
        };
        Ok(super::finish_grant(grant, g))
    }

    /// `OWNER TO role` after `ALTER LARGE OBJECT oid`, or `None` for another
    /// form, which only checks the object exists.
    pub(super) fn parse_large_object_owner(
        &mut self,
        oid: &str,
    ) -> Result<Option<Statement>, ParseError> {
        if !self.peek_keyword_ident("owner") {
            return Ok(None);
        }
        let role = self.parse_owner_to_role()?;
        Ok(Some(Statement::AlterObjectOwner {
            if_exists: false,
            kind: AlterObjectKind::LargeObject,
            name: String::from(oid),
            args: None,
            role,
        }))
    }

    fn large_object_oid(&mut self) -> Result<String, ParseError> {
        match self.advance() {
            Token::Integer(n) => Ok(alloc::format!("{n}")),
            other => Err(self.err(alloc::format!("expected large object oid, got {other:?}"))),
        }
    }
}
