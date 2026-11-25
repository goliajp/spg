//! `CREATE TYPE name AS RANGE (key = value, …)`, after `RANGE`: the keys in
//! any case and order, each once, with PostgreSQL 18.6's wordings for an
//! unknown or repeated one and for a missing subtype.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::RangeTypeOptions;
use crate::lexer::Token;

impl Parser {
    pub(super) fn parse_range_type_options(&mut self) -> Result<RangeTypeOptions, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected '(' after RANGE, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (mut subtype, mut unrecognized) = (None, None);
        let mut names: [Option<Vec<String>>; 5] = Default::default();
        const KEYS: [&str; 5] = [
            "subtype_opclass",
            "collation",
            "canonical",
            "subtype_diff",
            "multirange_type_name",
        ];
        loop {
            let at = self.pos;
            let key = self.expect_one_ident()?.to_ascii_lowercase();
            if !matches!(self.peek(), Token::Eq) {
                return Err(self.err(alloc::format!(
                    "expected = after {key}, got {:?}",
                    self.peek()
                )));
            }
            self.advance();
            let repeated = if key == "subtype" {
                let (ty, _, _, user, _, _, _, _, _, _, _, _, _, _) =
                    self.parse_type_with_implied_flags()?;
                subtype.replace((ty, user)).is_some()
            } else if let Some(i) = KEYS.iter().position(|k| *k == key) {
                let parts = self.name_parts()?;
                names[i].replace(parts).is_some()
            } else {
                // refused after parsing, as PostgreSQL does, so its value is passed over
                unrecognized.get_or_insert(key);
                self.skip_option_value();
                false
            };
            if repeated {
                return Err(ParseError {
                    message: String::from("conflicting or redundant options"),
                    token_pos: at,
                    body_pos: None,
                });
            }
            match self.advance() {
                Token::Comma => continue,
                Token::RParen => break,
                other => {
                    return Err(self.err(alloc::format!(
                        "expected , or ) in RANGE options, got {other:?}"
                    )));
                }
            }
        }
        let (subtype, subtype_user) = subtype.map_or((None, None), |(t, u)| (Some(t), u));
        let [
            subtype_opclass,
            collation,
            canonical,
            subtype_diff,
            multirange_type_name,
        ] = names;
        Ok(RangeTypeOptions {
            subtype,
            subtype_user,
            subtype_opclass,
            collation,
            canonical,
            subtype_diff,
            multirange_type_name,
            unrecognized,
        })
    }

    /// The tokens of one option's value, up to the `,` or `)` that ends it.
    fn skip_option_value(&mut self) {
        let mut depth = 0usize;
        loop {
            match self.peek() {
                Token::Comma | Token::RParen if depth == 0 => return,
                Token::Eof => return,
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                _ => {}
            }
            self.advance();
        }
    }

    /// A name as its dot-separated parts.
    fn name_parts(&mut self) -> Result<Vec<String>, ParseError> {
        let mut parts = alloc::vec![self.expect_one_ident()?];
        while matches!(self.peek(), Token::Dot) {
            self.advance();
            parts.push(self.expect_one_ident()?);
        }
        Ok(parts)
    }
}
