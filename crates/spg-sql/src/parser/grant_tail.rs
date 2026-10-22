//! What ends a GRANT or REVOKE: the roles, GRANT's `WITH GRANT OPTION`, and
//! REVOKE's `CASCADE` or `RESTRICT`.

use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{GrantObject, GrantPriv, GrantStatement, RoleSpec};

pub(super) struct GrantTail {
    grantees: Vec<RoleSpec>,
    grant_option: bool,
    cascade: bool,
}

impl GrantTail {
    pub(super) fn statement(
        self,
        privileges: Vec<GrantPriv>,
        object: GrantObject,
    ) -> GrantStatement {
        GrantStatement {
            privileges,
            object,
            grantees: self.grantees,
            grant_option: self.grant_option,
            cascade: self.cascade,
        }
    }
}

impl Parser {
    /// [`Self::strict_grant_tail`], then anything else to the statement's end.
    pub(super) fn grant_tail(
        &mut self,
        grant: bool,
        grant_option: bool,
    ) -> Result<GrantTail, ParseError> {
        let tail = self.strict_grant_tail(grant, grant_option)?;
        self.consume_until_statement_boundary();
        Ok(tail)
    }

    /// `TO | FROM <roles> [WITH GRANT OPTION] [CASCADE | RESTRICT]`.
    pub(super) fn strict_grant_tail(
        &mut self,
        grant: bool,
        mut grant_option: bool,
    ) -> Result<GrantTail, ParseError> {
        let grantees = self.parse_grantee_list(grant)?;
        if grant && self.peek_keyword_ident("with") {
            self.advance();
            self.expect_keyword_ident("grant")?;
            self.expect_keyword_ident("option")?;
            grant_option = true;
        }
        let cascade = !grant && self.peek_keyword_ident("cascade");
        if !grant && (cascade || self.peek_keyword_ident("restrict")) {
            self.advance();
        }
        Ok(GrantTail {
            grantees,
            grant_option,
            cascade,
        })
    }
}
