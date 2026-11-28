//! JSON_TABLE's COLUMNS list and its top-level ON ERROR: each column's
//! wrapper, quotes and behaviors in the syntax JSON_QUERY and JSON_VALUE
//! take, judged against what the column's kind takes as PostgreSQL 18.6
//! judges them.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::sqljson_calls::Behavior;
use super::{ParseError, Parser};
use crate::ast::{JsonTableColumn, JsonTableOnBehavior, JsonWrapper};
use crate::lexer::Token;

fn behavior((kw, e, _): Behavior) -> JsonTableOnBehavior {
    match kw {
        "error" => JsonTableOnBehavior::Error,
        "empty array" => JsonTableOnBehavior::EmptyArray,
        "empty object" => JsonTableOnBehavior::EmptyObject,
        "true" => JsonTableOnBehavior::True,
        "false" => JsonTableOnBehavior::False,
        "unknown" => JsonTableOnBehavior::Unknown,
        "default" => JsonTableOnBehavior::Default(Box::new(e)),
        _ => JsonTableOnBehavior::Null,
    }
}

impl Parser {
    /// v7.39 (round 205) — `( <coldef> [, <coldef>]* )`.
    #[inline(never)]
    pub(super) fn parse_json_table_columns(&mut self) -> Result<Vec<JsonTableColumn>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err("expected '(' after COLUMNS".into()));
        }
        self.advance();
        let mut cols = Vec::new();
        loop {
            cols.push(self.parse_json_table_one_column()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!(
                "expected ')' after JSON_TABLE COLUMNS, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(cols)
    }

    /// The table's `{ERROR | EMPTY [ARRAY]} ON ERROR`, `Null` where none is written.
    pub(super) fn json_table_on_error(&mut self) -> Result<JsonTableOnBehavior, ParseError> {
        let Some(b) = self.sqljson_behavior()? else {
            return Ok(JsonTableOnBehavior::Null);
        };
        let at = b.2;
        if !matches!(self.advance(), Token::On) {
            return Err(self.err(String::from("expected ON after a JSON_TABLE behavior")));
        }
        self.expect_word("error", "JSON_TABLE")?;
        match behavior(b) {
            b @ (JsonTableOnBehavior::Error | JsonTableOnBehavior::EmptyArray) => Ok(b),
            _ => Err(self.err_at(
                at,
                String::from(
                    "invalid ON ERROR behavior\nDETAIL:  Only EMPTY [ ARRAY ] or ERROR is allowed in the top-level ON ERROR clause.",
                ),
            )),
        }
    }

    fn parse_json_table_one_column(&mut self) -> Result<JsonTableColumn, ParseError> {
        // NESTED [PATH] '<p>' COLUMNS (...)
        if self.eat_word("nested") {
            self.eat_word("path");
            let path = self.parse_json_string_literal("NESTED PATH")?;
            self.expect_word("columns", "NESTED PATH")?;
            let columns = self.parse_json_table_columns()?;
            return Ok(JsonTableColumn::Nested { path, columns });
        }
        let name_at = self.pos;
        let name = match self.advance() {
            Token::Ident(s) | Token::QuotedIdent(s) => s,
            other => return Err(self.err(format!("expected column name, got {other:?}"))),
        };
        if matches!(self.peek(), Token::For) {
            self.advance();
            self.expect_word("ordinality", "FOR ORDINALITY")?;
            return Ok(JsonTableColumn::Ordinality { name });
        }
        let ty = self.parse_column_type_name()?;
        let mut format_json = self.eat_format_json()?;
        let exists = self.eat_word("exists");
        let mut path = format!("$.{name}");
        if self.eat_word("path") {
            path = self.parse_json_string_literal("column PATH")?;
        }
        // FORMAT JSON after PATH, an alternate placement
        format_json |= !exists && self.eat_format_json()?;
        let (wrapper, quotes) = if exists {
            ("", "")
        } else {
            self.sqljson_wrapper_and_quotes(name_at)?
        };
        let wrapper = match wrapper {
            "without" => JsonWrapper::Without,
            "conditional" => JsonWrapper::Conditional,
            "unconditional" => JsonWrapper::Unconditional,
            _ => JsonWrapper::Unspecified,
        };
        let omit_quotes = (!quotes.is_empty()).then_some(quotes == "omit");
        let shown = format!("{ty}").to_ascii_lowercase();
        let formatted = format_json
            || wrapper != JsonWrapper::Unspecified
            || omit_quotes.is_some()
            || matches!(shown.as_str(), "json" | "jsonb")
            || shown.ends_with(']');
        let (kind, allowed, list): (&str, &[&str], &str) = if exists {
            (
                "EXISTS",
                &["error", "true", "false", "unknown"],
                "ERROR, TRUE, FALSE, or UNKNOWN",
            )
        } else if formatted {
            (
                "formatted",
                &["error", "null", "empty array", "empty object", "default"],
                "ERROR, NULL, EMPTY ARRAY, EMPTY OBJECT, or DEFAULT expression",
            )
        } else {
            (
                "scalar",
                &["error", "null", "default"],
                "ERROR, NULL, or DEFAULT expression",
            )
        };
        let mut on_empty = JsonTableOnBehavior::Null;
        let mut on_error = JsonTableOnBehavior::Null;
        let mut seen_error = false;
        while let Some(b) = self.sqljson_behavior()? {
            if !matches!(self.advance(), Token::On) {
                return Err(self.err(String::from("expected ON after JSON_TABLE column behavior")));
            }
            let on = if !exists && !seen_error && self.eat_word("empty") {
                "EMPTY"
            } else {
                self.expect_word("error", "JSON_TABLE column")?;
                seen_error = true;
                "ERROR"
            };
            if !allowed.contains(&b.0) {
                return Err(self.err_at(
                    b.2,
                    format!(
                        "invalid ON {on} behavior for column \"{name}\"\nDETAIL:  Only {list} is allowed in ON {on} for {kind} columns."
                    ),
                ));
            }
            *(if on == "EMPTY" {
                &mut on_empty
            } else {
                &mut on_error
            }) = behavior(b);
            if seen_error {
                break;
            }
        }
        Ok(JsonTableColumn::Regular {
            name,
            ty,
            path,
            exists,
            format_json,
            wrapper,
            omit_quotes,
            on_empty,
            on_error,
        })
    }

    fn eat_format_json(&mut self) -> Result<bool, ParseError> {
        if !self.eat_word("format") {
            return Ok(false);
        }
        self.expect_word("json", "FORMAT JSON")?;
        Ok(true)
    }
}
