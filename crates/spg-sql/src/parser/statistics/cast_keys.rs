//! PostgreSQL scalar casts around a statistics column.

use alloc::string::String;
use alloc::vec::Vec;

use super::super::{Parser, unreserved_keyword_text};
use crate::ast::{CastTarget, Expr, SrcToken, StatisticsCast, StatisticsKey, quote_ident};
use crate::lexer::Token;

impl Parser {
    pub(super) fn statistics_cast_key(&self, expr: Expr, token: SrcToken) -> Option<StatisticsKey> {
        let written = &self.tokens[token.index()?..self.pos];
        let mut spellings = written
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(index, token)| {
                matches!(token, Token::As | Token::DoubleColon).then_some(&written[index + 1..])
            });
        let mut targets = Vec::new();
        let mut source = expr;
        while let Expr::Cast { expr, target } = source {
            targets.push(statistics_cast(spellings.next()?, target)?);
            source = *expr;
        }
        targets.reverse();
        let Expr::Column(column) = source else {
            return None;
        };
        if column.token.is_whole_row() {
            return None;
        }
        let mut parts = Vec::new();
        let mut at = column.token.index()?;
        while matches!(self.tokens.get(at + 1), Some(Token::Dot)) {
            let part = match self.tokens.get(at)? {
                Token::Ident(name) | Token::QuotedIdent(name) => name.clone(),
                keyword => unreserved_keyword_text(keyword)?,
            };
            parts.push(part);
            at += 2;
        }
        if parts.len() > 3 {
            return None;
        }
        Some(StatisticsKey::Cast {
            qualifier: parts,
            name: column.name,
            targets,
            column_token: column.token,
            token,
        })
    }
}

// The normal cast parser also accepts compatibility spellings such as
// DOUBLE. Require a PostgreSQL scalar spelling before considering an identity.
fn statistics_cast(written: &[Token], target: CastTarget) -> Option<StatisticsCast> {
    let (written, qualified) = match written {
        [
            Token::Ident(schema) | Token::QuotedIdent(schema),
            Token::Dot,
            rest @ ..,
        ] if schema == "pg_catalog" => (rest, true),
        [_, Token::Dot, ..] => return None,
        _ => (written, false),
    };
    let [name, Token::RParen | Token::As | Token::DoubleColon, ..] = written else {
        return None;
    };
    let (name, quoted) = match name {
        Token::Ident(name) => (name, false),
        Token::QuotedIdent(name) => (name, true),
        _ => return None,
    };
    let is_type_ident = matches!(
        name.as_str(),
        "int2"
            | "int4"
            | "int8"
            | "float4"
            | "float8"
            | "bool"
            | "text"
            | "date"
            | "jsonb"
            | "uuid"
            | "bytea"
    );
    let is_type_keyword = matches!(
        name.as_str(),
        "smallint" | "int" | "integer" | "bigint" | "real" | "float" | "boolean"
    );
    if !(is_type_ident || is_type_keyword && !quoted && !qualified) {
        return None;
    }
    let mut spelling = String::new();
    if qualified {
        spelling.push_str("pg_catalog.");
    }
    if quoted {
        spelling.push_str(&quote_ident(name));
    } else {
        spelling.push_str(name);
    }
    Some(StatisticsCast {
        target,
        spelling,
        unqualified_name: (is_type_ident && !qualified).then(|| name.clone()),
    })
}
