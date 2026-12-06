//! Storage options whose ALTER TABLE lock mode depends on the option.

use alloc::vec::Vec;

use super::{Parser, Token};
use crate::ast::AlterTableTarget;

pub(super) enum Action {
    Set,
    Reset,
}

impl Parser {
    pub(super) fn parse_alter_storage_parameters(
        &mut self,
        action: Action,
    ) -> Vec<AlterTableTarget> {
        let target = if self.mysql_dialect {
            None
        } else {
            use Token::{Comma, Eof, Eq, Ident, Integer, LParen, QuotedIdent, RParen, Semicolon};
            let tokens = &self.tokens[self.pos..];
            match (action, tokens) {
                (
                    Action::Set,
                    [
                        LParen,
                        Ident(name) | QuotedIdent(name),
                        Eq,
                        value,
                        RParen,
                        Comma | Eof | Semicolon,
                        ..,
                    ],
                ) if name == "fillfactor" => {
                    let value = match value {
                        Integer(value) => Some(*value),
                        Token::String(value) => value.parse().ok(),
                        _ => None,
                    };
                    value
                        .filter(|value| (10..=100).contains(value))
                        .map(|value| AlterTableTarget::SetFillFactor(Some(value)))
                }
                (
                    Action::Reset,
                    [
                        LParen,
                        Ident(name) | QuotedIdent(name),
                        RParen,
                        Comma | Eof | Semicolon,
                        ..,
                    ],
                ) if name == "fillfactor" => Some(AlterTableTarget::SetFillFactor(None)),
                _ => None,
            }
        };
        self.consume_subaction();
        target.into_iter().collect()
    }
}
