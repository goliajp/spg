//! PostgreSQL scalar casts around a statistics column.

use alloc::string::String;
use alloc::vec::Vec;

use super::super::{ParseError, Parser, unreserved_keyword_text};
use crate::ast::{CastTarget, Expr, SrcToken, StatisticsCast, StatisticsKey};
use crate::lexer::Token;

mod modifiers;

impl Parser {
    pub(super) fn parse_statistics_expression(
        &mut self,
    ) -> Result<(Expr, Vec<Token>, SrcToken), ParseError> {
        let start = self.pos;
        // advance takes ownership of tokens, so retain just this key's spelling
        let mut depth = 0;
        let mut end = start;
        for token in &self.tokens[start..] {
            end += 1;
            match token {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        let spelling = self.tokens[start..end].to_vec();
        let expr = self.parse_paren_expr("statistics key")?;
        Ok((expr, spelling, SrcToken::at(start)))
    }
}

pub(super) fn cast_key(
    expr: Expr,
    written: &[Token],
    token: SrcToken,
    precision_warnings: Vec<String>,
) -> Option<StatisticsKey> {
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
    let at = column.token.index()?.checked_sub(token.index()?)?;
    let (mut qualifier, _) = column_parts(written, at);
    let name = qualifier.pop()?;
    if qualifier.len() > 3 {
        return None;
    }
    Some(StatisticsKey::Cast {
        qualifier,
        name,
        targets,
        precision_warnings,
        column_token: column.token,
        token,
    })
}

pub(super) fn column_parts(tokens: &[Token], start: usize) -> (Vec<String>, usize) {
    let mut parts = Vec::new();
    let mut at = start;
    let mut end = start;
    while let Some(token) = tokens.get(at) {
        let name = match token {
            Token::Ident(name) | Token::QuotedIdent(name) => name.clone(),
            keyword => match unreserved_keyword_text(keyword) {
                Some(name) => name,
                None => break,
            },
        };
        parts.push(name);
        end = at + 1;
        if !matches!(tokens.get(end), Some(Token::Dot)) {
            break;
        }
        at = end + 1;
    }
    (parts, end)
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
    let modified = match &target {
        CastTarget::Named(name) => modifiers::spelling(written, name, qualified),
        CastTarget::Timestamp => modifiers::spelling(written, "timestamp", qualified),
        CastTarget::Timestamptz => modifiers::spelling(written, "timestamptz", qualified),
        _ => None,
    };
    let (spelling, unqualified_name) = modified.or_else(|| scalar_spelling(written, qualified))?;
    Some(StatisticsCast {
        target,
        spelling,
        unqualified_name,
    })
}

fn scalar_spelling(written: &[Token], qualified: bool) -> Option<(String, Option<String>)> {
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
    let is_type_keyword = !quoted
        && !qualified
        && matches!(
            name.as_str(),
            "smallint" | "int" | "integer" | "bigint" | "real" | "float" | "boolean"
        );
    if !is_type_ident && !is_type_keyword {
        return None;
    }
    let mut spelling = String::new();
    if qualified {
        spelling.push_str("pg_catalog.");
    }
    if quoted {
        spelling.push('"');
    }
    spelling.push_str(name);
    if quoted {
        spelling.push('"');
    }
    Some((
        spelling,
        (is_type_ident && !qualified).then(|| name.clone()),
    ))
}
