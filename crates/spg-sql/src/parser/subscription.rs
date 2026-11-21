//! `ALTER SUBSCRIPTION`.

use alloc::format;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{
    AlterObjectKind, AlterSubscriptionAction, AlterSubscriptionStatement, PublicationOption,
    PublicationVerb, Statement,
};
use crate::lexer::Token;

impl Parser {
    /// After `ALTER SUBSCRIPTION`.
    pub(super) fn parse_alter_subscription(&mut self) -> Result<Statement, ParseError> {
        let name = self.expect_ident_like()?;
        if self.peek_keyword_ident("owner") {
            let role = self.parse_owner_to_role()?;
            return Ok(Statement::AlterObjectOwner {
                if_exists: false,
                kind: AlterObjectKind::Subscription,
                name,
                args: None,
                role,
            });
        }
        let publication = |verb| AlterSubscriptionAction::Publication {
            verb,
            names: Vec::new(),
            options: Vec::new(),
        };
        let action = if self.peek_keyword_ident("rename") {
            AlterSubscriptionAction::Rename(self.parse_rename_to_name()?)
        } else if self.peek_keyword_ident("enable") {
            self.advance();
            AlterSubscriptionAction::Enable
        } else if self.peek_keyword_ident("disable") {
            self.advance();
            AlterSubscriptionAction::Disable
        } else if matches!(self.peek(), Token::Connection) {
            self.advance();
            AlterSubscriptionAction::Connection(self.expect_string_literal()?)
        } else if self.peek_keyword_ident("refresh") {
            self.advance();
            self.expect_publication()?;
            AlterSubscriptionAction::Refresh(self.subscription_with()?)
        } else if self.peek_keyword_ident("skip") {
            self.advance();
            AlterSubscriptionAction::Skip(self.parse_publication_options()?)
        } else if self.peek_keyword_ident("set") {
            self.advance();
            if matches!(self.peek(), Token::LParen) {
                AlterSubscriptionAction::Options(self.parse_publication_options()?)
            } else {
                publication(PublicationVerb::Set)
            }
        } else if self.peek_keyword_ident("add") {
            self.advance();
            publication(PublicationVerb::Add)
        } else if matches!(self.peek(), Token::Drop) {
            self.advance();
            publication(PublicationVerb::Drop)
        } else {
            return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
        };
        let action = match action {
            AlterSubscriptionAction::Publication { verb, .. } => {
                self.expect_publication()?;
                let mut names = alloc::vec![self.expect_ident_like()?];
                while matches!(self.peek(), Token::Comma) {
                    self.advance();
                    names.push(self.expect_ident_like()?);
                }
                let options = self.subscription_with()?;
                AlterSubscriptionAction::Publication {
                    verb,
                    names,
                    options,
                }
            }
            other => other,
        };
        Ok(Statement::AlterSubscription(AlterSubscriptionStatement {
            name,
            action,
        }))
    }

    fn expect_publication(&mut self) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::Publication) {
            return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        Ok(())
    }

    /// An optional `WITH (…)`.
    fn subscription_with(&mut self) -> Result<Vec<PublicationOption>, ParseError> {
        if !self.peek_keyword_ident("with") {
            return Ok(Vec::new());
        }
        self.advance();
        self.parse_publication_options()
    }
}
