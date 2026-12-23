use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser, is_json_each_name};
use crate::ast::{CallSyntax, Expr, TableRef};
use crate::lexer::Token;

struct RowsFromItems {
    calls: Vec<(String, Vec<Expr>)>,
    arrays: Option<Vec<Expr>>,
}

impl Parser {
    /// Whether `LATERAL <fn>(` or `LATERAL ROWS FROM (` is next. The
    /// `json_each` family has an arm of its own that reads the word.
    pub(super) fn at_lateral_function(&self) -> bool {
        let named = |i: usize| match self.tokens.get(self.pos + i) {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => Some(s.as_str()),
            _ => None,
        };
        let rows_from = named(1).is_some_and(|s| s.eq_ignore_ascii_case("rows"))
            && matches!(self.tokens.get(self.pos + 2), Some(Token::From))
            && matches!(self.tokens.get(self.pos + 3), Some(Token::LParen));
        named(0).is_some_and(|s| s.eq_ignore_ascii_case("lateral"))
            && named(1).is_some_and(|s| !is_json_each_name(s))
            && (matches!(self.tokens.get(self.pos + 2), Some(Token::LParen))
                || self.schema_function_at(1)
                || rows_from)
    }

    pub(super) fn parse_rows_from(&mut self) -> Result<TableRef, ParseError> {
        self.advance(); // ROWS
        self.advance(); // FROM
        self.advance(); // (
        let RowsFromItems { calls, arrays } = self.parse_rows_from_items()?;
        let with_ordinality = self.absorb_with_ordinality();
        let (alias, unnest_column_aliases) = self.parse_optional_alias_with_columns()?;
        let name = alias.clone().unwrap_or_else(|| "rows".to_string());
        let correlated = calls
            .iter()
            .any(|(_, a)| a.iter().any(Self::expr_has_any_column));
        let mut item = TableRef {
            name,
            alias,
            unnest_column_aliases,
            with_ordinality,
            ..Default::default()
        };
        if let Some(arrays) = arrays {
            let array = if let [one] = arrays.as_slice() {
                one.clone()
            } else {
                Expr::FunctionCall {
                    syntax: CallSyntax::Written,
                    name: "__unnest_zip".to_string(),
                    args: arrays,
                }
            };
            item.unnest_expr = Some(Box::new(array));
        } else {
            item.rows_from = Some(calls);
        }
        Ok(if correlated {
            Self::wrap_correlated_srf(item)
        } else {
            item
        })
    }

    fn parse_rows_from_items(&mut self) -> Result<RowsFromItems, ParseError> {
        let mut calls = Vec::new();
        let mut arrays = Some(Vec::new());
        loop {
            let (name, args) = self.parse_rows_from_call()?;
            if name == "unnest" && args.len() != 1 {
                return Err(self.err("unnest inside ROWS FROM takes exactly one array".into()));
            }
            if let Some(lowered) = array_form(&name, &args) {
                if let Some(arrays) = &mut arrays {
                    arrays.push(lowered.clone());
                }
                // keep an explicit UNNEST distinguishable from an array-backed function
                if name == "unnest" {
                    calls.push(("__rows_from_unnest".to_string(), args));
                } else {
                    calls.push(("__array".to_string(), alloc::vec![lowered]));
                }
            } else {
                arrays = None;
                calls.push((name, args));
            }
            match self.peek() {
                Token::Comma => {
                    self.advance();
                }
                Token::RParen => {
                    self.advance();
                    return Ok(RowsFromItems { calls, arrays });
                }
                _ => {
                    return Err(self.err(alloc::format!(
                        "expected ')' to close ROWS FROM, got {:?}",
                        self.peek()
                    )));
                }
            }
        }
    }

    fn parse_rows_from_call(&mut self) -> Result<(String, Vec<Expr>), ParseError> {
        let bare = self.at_bare_position();
        let name = self.expect_ident_like()?.to_ascii_lowercase();
        self.note_older_from_call(self.consumed_pos(), &name);
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected '(' after {name} in ROWS FROM, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let mut args = Vec::new();
        if !matches!(self.peek(), Token::RParen) {
            loop {
                args.push(self.parse_expr(0)?);
                self.refuse_bare_position(bare)?;
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after {name}() arguments in ROWS FROM, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok((name, args))
    }
}

fn array_form(name: &str, args: &[Expr]) -> Option<Expr> {
    let array_fn = match name {
        "unnest" => return args.first().cloned(),
        "string_to_table" => "string_to_array",
        "regexp_split_to_table" => "__regexp_split_to_table",
        "jsonb_array_elements"
        | "json_array_elements"
        | "jsonb_array_elements_text"
        | "json_array_elements_text"
        | "jsonb_object_keys"
        | "json_object_keys"
        | "skeys"
        | "svals"
        | "generate_subscripts" => name,
        _ => return None,
    };
    Some(Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: array_fn.to_string(),
        args: args.to_vec(),
    })
}
