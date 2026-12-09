//! `ALTER TYPE name` actions on a composite type's attributes:
//! `ADD ATTRIBUTE`, `DROP ATTRIBUTE`, `ALTER ATTRIBUTE … TYPE`, separated by
//! commas, and `RENAME ATTRIBUTE … TO …`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AttributeAction, Statement};
use crate::lexer::Token;

impl Parser {
    /// The attribute actions after `ALTER TYPE type_name`, or `None` when
    /// the next words are not one.
    pub(super) fn parse_type_attributes(
        &mut self,
        type_name: &str,
    ) -> Result<Option<Statement>, ParseError> {
        if !self.at_attribute_action() {
            return Ok(None);
        }
        let mut actions = Vec::new();
        loop {
            actions.push(self.parse_attribute_action()?);
            self.consume_drop_behaviour();
            if !matches!(self.peek(), Token::Comma) || actions.iter().any(is_rename) {
                break;
            }
            self.advance();
        }
        Ok(Some(Statement::AlterTypeAttributes {
            type_name: String::from(type_name),
            actions,
        }))
    }

    fn at_attribute_action(&self) -> bool {
        let verb = match self.peek() {
            Token::Drop => true,
            Token::Ident(s) => ["add", "alter", "rename"]
                .iter()
                .any(|w| s.eq_ignore_ascii_case(w)),
            _ => false,
        };
        verb && matches!(
            self.tokens.get(self.pos + 1),
            Some(Token::Ident(s)) if s.eq_ignore_ascii_case("attribute")
        )
    }

    fn parse_attribute_action(&mut self) -> Result<AttributeAction, ParseError> {
        if !self.at_attribute_action() {
            return Err(self.err(alloc::format!(
                "expected ADD, DROP or ALTER ATTRIBUTE, got {:?}",
                self.peek()
            )));
        }
        let verb = match self.advance() {
            Token::Drop => String::from("drop"),
            Token::Ident(s) => s.to_ascii_lowercase(),
            _ => String::new(),
        };
        self.advance(); // ATTRIBUTE
        Ok(match verb.as_str() {
            "add" => {
                let name = self.expect_ident_like()?;
                let (ty, user_type, collation) = self.parse_attribute_type()?;
                AttributeAction::Add {
                    typmod: self.declared_typmod(&ty),
                    name,
                    ty,
                    user_type,
                    collation,
                    ndims: self.array_ndims,
                }
            }
            "drop" => {
                let if_exists = self.parse_if_exists();
                let name = self.expect_ident_like()?;
                AttributeAction::Drop { name, if_exists }
            }
            "alter" => {
                let name = self.expect_ident_like()?;
                if self.peek_keyword_ident("set") {
                    self.advance();
                    self.expect_keyword_ident("data")?;
                }
                self.expect_keyword_ident("type")?;
                let (ty, user_type, collation) = self.parse_attribute_type()?;
                AttributeAction::SetType {
                    typmod: self.declared_typmod(&ty),
                    name,
                    ty,
                    user_type,
                    collation,
                    ndims: self.array_ndims,
                }
            }
            _ => {
                let from = self.expect_ident_like()?;
                if matches!(self.peek(), Token::To) {
                    self.advance();
                } else {
                    self.expect_keyword_ident("to")?;
                }
                let to = self.expect_ident_like()?;
                AttributeAction::Rename { from, to }
            }
        })
    }

    /// A type, the user type it names and the collation it declares.
    fn parse_attribute_type(
        &mut self,
    ) -> Result<(crate::ast::ColumnTypeName, Option<String>, Option<String>), ParseError> {
        let (ty, _, _, user_type, _, explicit, written, ..) =
            self.parse_type_with_implied_flags()?;
        Ok((ty, user_type, written.filter(|_| explicit)))
    }
}

fn is_rename(a: &AttributeAction) -> bool {
    matches!(a, AttributeAction::Rename { .. })
}
