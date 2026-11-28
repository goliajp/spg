//! The SQL/JSON query functions, written in a syntax of their own:
//! `JSON_EXISTS(ctx, path [PASSING v AS n, …] [b ON ERROR])`,
//! `JSON_VALUE(ctx, path [PASSING …] [RETURNING type] [b ON EMPTY] [b ON
//! ERROR])` and `JSON_QUERY(ctx, path [PASSING …] [RETURNING type [FORMAT
//! JSON]] [wrapper] [quotes] [b ON EMPTY] [b ON ERROR])`. Each is lowered
//! onto a call marked `CallSyntax::Sql`, its arguments in a fixed order:
//! the context item, the path, the RETURNING type as a cast of NULL (NULL
//! where none is written), the wrapper and quotes keywords, each behavior
//! as its keyword and its DEFAULT expression, then the PASSING pairs.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{BinOp, CallSyntax, Expr, Literal, UnOp};
use crate::lexer::Token;

fn word(s: &str) -> Expr {
    Expr::Literal(Literal::String(String::from(s)))
}

fn null() -> Expr {
    Expr::Literal(Literal::Null)
}

/// A DEFAULT behavior's expression is a constant, a function call or an
/// operator; a column, CASE, COALESCE, a row or an array is not.
fn default_top_ok(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) | Expr::Like { .. } => true,
        Expr::Cast { expr, .. } => matches!(**expr, Expr::Column(_)) || default_top_ok(expr),
        Expr::FunctionCall { name, .. } => !matches!(
            name.to_ascii_lowercase().as_str(),
            "coalesce" | "nullif" | "greatest" | "least" | "row"
        ),
        Expr::Binary { op, .. } => !matches!(op, BinOp::And | BinOp::Or),
        Expr::Unary { op, .. } => !matches!(op, UnOp::Not),
        _ => false,
    }
}

/// A behavior as written: its keyword, for DEFAULT its expression, and
/// the token it starts at.
pub(super) type Behavior = (&'static str, Expr, usize);

impl Parser {
    /// A SQL/JSON query call, its `(` read; `None` where `lower` is not one.
    pub(super) fn parse_sqljson_head(&mut self, lower: &str) -> Result<Option<Expr>, ParseError> {
        // the call's name, two tokens back, is where a misplaced clause points
        let call_at = self.pos.saturating_sub(2);
        let (name, what) = match lower {
            "json_exists" => ("__json_exists", "JSON_EXISTS"),
            "json_value" => ("__json_value", "JSON_VALUE"),
            "json_query" => ("__json_query", "JSON_QUERY"),
            _ => return Ok(None),
        };
        if self.mysql_dialect {
            return Ok(None);
        }
        let ctx = self.parse_expr(0)?;
        self.skip_format_json()?;
        if !matches!(self.advance(), Token::Comma) {
            return Err(self.err(format!("expected ',' after the context item of {what}")));
        }
        let path = self.parse_expr(0)?;
        let mut passing = Vec::new();
        if self.eat_word("passing") {
            loop {
                let v = self.parse_expr(0)?;
                self.skip_format_json()?;
                if !matches!(self.advance(), Token::As) {
                    return Err(self.err(format!("expected AS in the PASSING clause of {what}")));
                }
                passing.push(word(&self.expect_ident_like()?));
                passing.push(v);
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
        }
        let mut returning = null();
        if name != "__json_exists" && self.eat_word("returning") {
            let target = self.parse_cast_target()?;
            returning = Expr::Cast {
                expr: Box::new(null()),
                target,
            };
            if self.eat_word("format") {
                self.expect_word("json", what)?;
                if name == "__json_value" {
                    return Err(self.err(String::from(
                        "cannot specify FORMAT JSON in RETURNING clause of JSON_VALUE()",
                    )));
                }
                if self.eat_word("encoding") {
                    self.expect_ident_like()?;
                }
            }
        }
        let (wrapper, quotes) = if name == "__json_query" {
            self.sqljson_wrapper_and_quotes(call_at)?
        } else {
            ("", "")
        };
        let (on_empty, on_error) = self.sqljson_behaviors(name, what)?;
        self.close_xml_call(what)?;
        let mut args = alloc::vec![ctx, path, returning, word(wrapper), word(quotes)];
        args.extend([word(on_empty.0), on_empty.1, word(on_error.0), on_error.1]);
        args.extend(passing);
        Ok(Some(Expr::FunctionCall {
            syntax: CallSyntax::Sql,
            name: String::from(name),
            args,
        }))
    }

    /// `FORMAT JSON [ENCODING name]` after an input, which changes nothing.
    fn skip_format_json(&mut self) -> Result<(), ParseError> {
        if self.eat_word("format") {
            self.expect_word("json", "FORMAT JSON")?;
            if self.eat_word("encoding") {
                self.expect_ident_like()?;
            }
        }
        Ok(())
    }

    pub(super) fn sqljson_wrapper_and_quotes(
        &mut self,
        call_at: usize,
    ) -> Result<(&'static str, &'static str), ParseError> {
        let wrapper = if self.eat_word("without") {
            self.eat_word("array");
            self.expect_word("wrapper", "JSON_QUERY")?;
            "without"
        } else if self.eat_word("with") {
            let kind = if self.eat_word("conditional") {
                "conditional"
            } else {
                self.eat_word("unconditional");
                "unconditional"
            };
            self.eat_word("array");
            self.expect_word("wrapper", "JSON_QUERY")?;
            kind
        } else {
            ""
        };
        let quotes = if self.eat_word("keep") {
            "keep"
        } else if self.eat_word("omit") {
            "omit"
        } else {
            return Ok((wrapper, ""));
        };
        self.expect_word("quotes", "JSON_QUERY")?;
        if matches!(self.peek(), Token::On) {
            self.advance();
            self.expect_word("scalar", "JSON_QUERY")?;
            self.expect_word("string", "JSON_QUERY")?;
        }
        if quotes == "omit" && matches!(wrapper, "conditional" | "unconditional") {
            return Err(self.err_at(
                call_at,
                String::from(
                    "SQL/JSON QUOTES behavior must not be specified when WITH WRAPPER is used",
                ),
            ));
        }
        Ok((wrapper, quotes))
    }

    /// One behavior keyword, `None` where none is written.
    pub(super) fn sqljson_behavior(&mut self) -> Result<Option<Behavior>, ParseError> {
        let at = self.pos;
        let kw = match self.peek() {
            Token::Null => "null",
            Token::True => "true",
            Token::False => "false",
            Token::Default => {
                self.advance();
                let e = self.parse_expr(0)?;
                if !default_top_ok(&e) {
                    return Err(self.err_at(
                        at + 1,
                        String::from(
                            "can only specify a constant, non-aggregate function, or operator expression for DEFAULT",
                        ),
                    ));
                }
                return Ok(Some(("default", e, at)));
            }
            Token::Ident(s) if s.eq_ignore_ascii_case("error") => "error",
            Token::Ident(s) if s.eq_ignore_ascii_case("unknown") => "unknown",
            Token::Ident(s) if s.eq_ignore_ascii_case("empty") => {
                self.advance();
                let kind = if self.eat_word("object") {
                    "empty object"
                } else {
                    self.eat_word("array");
                    "empty array"
                };
                return Ok(Some((kind, null(), at)));
            }
            _ => return Ok(None),
        };
        self.advance();
        Ok(Some((kw, null(), at)))
    }

    /// `b ON EMPTY` then `b ON ERROR`, either left out, each judged against
    /// the behaviors `name` takes there.
    fn sqljson_behaviors(
        &mut self,
        name: &str,
        what: &str,
    ) -> Result<(Behavior, Behavior), ParseError> {
        let none = || ("", null(), 0);
        let mut on_empty = none();
        let mut on_error = none();
        if let Some(b) = self.sqljson_behavior()? {
            if !matches!(self.advance(), Token::On) {
                return Err(self.err(format!("expected ON after a behavior in {what}")));
            }
            if name != "__json_exists" && self.eat_word("empty") {
                on_empty = b;
                if let Some(b) = self.sqljson_behavior()? {
                    if !matches!(self.advance(), Token::On) {
                        return Err(self.err(format!("expected ON after a behavior in {what}")));
                    }
                    self.expect_word("error", what)?;
                    on_error = b;
                }
            } else {
                self.expect_word("error", what)?;
                on_error = b;
            }
        }
        for (b, on) in [(&on_empty, "EMPTY"), (&on_error, "ERROR")] {
            let (allowed, list): (&[&str], &str) = match name {
                "__json_exists" => (
                    &["error", "true", "false", "unknown"],
                    "ERROR, TRUE, FALSE, or UNKNOWN",
                ),
                "__json_value" => (
                    &["error", "null", "default"],
                    "ERROR, NULL, or DEFAULT expression",
                ),
                _ => (
                    &["error", "null", "empty array", "empty object", "default"],
                    "ERROR, NULL, EMPTY ARRAY, EMPTY OBJECT, or DEFAULT expression",
                ),
            };
            if !b.0.is_empty() && !allowed.contains(&b.0) {
                return Err(self.err_at(b.2, format!(
                    "invalid ON {on} behavior\nDETAIL:  Only {list} is allowed in ON {on} for {what}()."
                )));
            }
        }
        Ok((on_empty, on_error))
    }
}
