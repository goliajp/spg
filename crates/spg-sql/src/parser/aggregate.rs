//! `CREATE`, `ALTER` and `DROP AGGREGATE`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser, unreserved_keyword_text};
use crate::ast::{AlterObjectKind, Statement};
use crate::lexer::{Token, keyword_text};

/// The attributes whose value is a type, and those naming a function.
const TYPE_KEYS: [&str; 3] = ["stype", "mstype", "basetype"];
const FUNCTION_KEYS: [&str; 8] = [
    "sfunc",
    "finalfunc",
    "combinefunc",
    "serialfunc",
    "deserialfunc",
    "msfunc",
    "minvfunc",
    "mfinalfunc",
];

impl Parser {
    /// At `AGGREGATE`, after `CREATE [OR REPLACE]`.
    pub(super) fn parse_create_aggregate(
        &mut self,
        or_replace: bool,
    ) -> Result<Statement, ParseError> {
        self.advance();
        let name = self.object_name()?;
        if !matches!(self.advance(), Token::LParen) {
            return Err(self.err(String::from("expected (")));
        }
        // the old spelling: `name (BASETYPE = t, SFUNC = …)`
        let old_style = matches!(self.tokens.get(self.pos + 1), Some(Token::Eq));
        let (args, order_by) = if old_style {
            (Some(Vec::new()), None)
        } else {
            let sig = self.aggregate_signature()?;
            if !matches!(self.advance(), Token::LParen) {
                return Err(self.err(String::from("expected (")));
            }
            sig
        };
        let mut options = self.aggregate_options()?;
        let args = match options.iter().position(|(k, _)| k == "basetype") {
            Some(i) if old_style => match options.remove(i).1 {
                Some(t) if t.eq_ignore_ascii_case("any") => None,
                Some(t) => Some(alloc::vec![t]),
                None => None,
            },
            _ => args,
        };
        Ok(Statement::CreateAggregate {
            name,
            or_replace,
            args,
            order_by,
            options,
        })
    }

    /// After the `(` of a signature: the argument types (`None` for `*`)
    /// and, for an ordered-set aggregate, those after `ORDER BY`; consumes
    /// the `)`.
    pub(super) fn aggregate_signature(
        &mut self,
    ) -> Result<(Option<Vec<String>>, Option<Vec<String>>), ParseError> {
        if matches!(self.peek(), Token::Star) {
            self.advance();
            self.expect_rparen()?;
            return Ok((None, None));
        }
        let mut args = Vec::new();
        let mut order_by = None;
        loop {
            match self.peek() {
                Token::RParen => {
                    self.advance();
                    return Ok((Some(args), order_by));
                }
                Token::Comma => {
                    self.advance();
                }
                Token::Order => {
                    self.advance();
                    if !matches!(self.advance(), Token::By) {
                        return Err(self.err(String::from("expected BY")));
                    }
                    order_by = Some(Vec::new());
                }
                _ => {
                    let ty = self.parse_signature_arg()?.ty;
                    match &mut order_by {
                        Some(o) => o.push(ty),
                        None => args.push(ty),
                    }
                }
            }
        }
    }

    pub(super) fn expect_rparen(&mut self) -> Result<(), ParseError> {
        match self.advance() {
            Token::RParen => Ok(()),
            other => Err(self.err(alloc::format!("expected ), got {other:?}"))),
        }
    }

    /// After the `(` of the attribute list; consumes the `)`. A flag
    /// (`FINALFUNC_EXTRA`) has no value.
    fn aggregate_options(&mut self) -> Result<Vec<(String, Option<String>)>, ParseError> {
        let mut options = Vec::new();
        loop {
            let key = self.expect_one_ident()?.to_ascii_lowercase();
            let value = if matches!(self.peek(), Token::Eq) {
                self.advance();
                Some(if TYPE_KEYS.contains(&key.as_str()) {
                    self.parse_signature_arg()?.ty
                } else if FUNCTION_KEYS.contains(&key.as_str()) {
                    self.object_name()?
                } else {
                    self.aggregate_value()?
                })
            } else {
                None
            };
            options.push((key, value));
            match self.advance() {
                Token::Comma => {}
                Token::RParen => return Ok(options),
                other => return Err(self.err(alloc::format!("expected , or ), got {other:?}"))),
            }
        }
    }

    /// Any other value, as written, up to the next `,` or `)`.
    fn aggregate_value(&mut self) -> Result<String, ParseError> {
        let mut out = String::new();
        let mut depth = 0usize;
        // an empty string is a value too: `INITCOND = ''`
        let start = self.pos;
        loop {
            let piece = match self.peek() {
                Token::Comma | Token::RParen if depth == 0 => break,
                Token::Eof | Token::Semicolon => break,
                Token::LParen => {
                    depth += 1;
                    String::from("(")
                }
                Token::RParen => {
                    depth -= 1;
                    String::from(")")
                }
                Token::String(s) | Token::Ident(s) | Token::QuotedIdent(s) => s.clone(),
                Token::Integer(n) => n.to_string(),
                Token::Numeric(s) => s.clone(),
                Token::Dot => String::from("."),
                Token::Comma => String::from(","),
                Token::Lt => String::from("<"),
                Token::Gt => String::from(">"),
                other => {
                    let word = unreserved_keyword_text(other)
                        .or_else(|| keyword_text(other).map(String::from));
                    let Some(word) = word else {
                        return Err(self.err(alloc::format!("expected a value, got {other:?}")));
                    };
                    word
                }
            };
            self.advance();
            if !out.is_empty() && !piece.starts_with(['.', ')', ',']) && !out.ends_with(['.', '('])
            {
                out.push(' ');
            }
            out.push_str(&piece);
        }
        if self.pos == start {
            return Err(self.err(String::from("expected a value")));
        }
        Ok(out)
    }

    /// `name(argtypes)` as ALTER and DROP AGGREGATE write it; `(*)` is no
    /// arguments.
    fn aggregate_with_signature(&mut self) -> Result<(String, Vec<String>), ParseError> {
        let name = self.object_name()?;
        if !matches!(self.advance(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected argument list after AGGREGATE {name}"
            )));
        }
        let (args, order_by) = self.aggregate_signature()?;
        let mut args = args.unwrap_or_default();
        args.extend(order_by.unwrap_or_default());
        Ok((name, args))
    }

    /// After `ALTER AGGREGATE`.
    pub(super) fn parse_alter_aggregate(&mut self) -> Result<Statement, ParseError> {
        let kind = AlterObjectKind::Aggregate;
        let (name, args) = self.aggregate_with_signature()?;
        let args = Some(args);
        if self.peek_keyword_ident("rename") {
            let new_name = self.parse_rename_to_name()?;
            return Ok(Statement::AlterObjectRename {
                if_exists: false,
                kind,
                name,
                args,
                new_name,
            });
        }
        if self.peek_keyword_ident("set") {
            self.advance();
            self.expect_keyword_ident("schema")?;
            let schema = self.expect_ident_like()?;
            return Ok(Statement::AlterObjectSetSchema {
                if_exists: false,
                kind,
                name,
                args,
                schema,
            });
        }
        let role = self.parse_owner_to_role()?;
        Ok(Statement::AlterObjectOwner {
            if_exists: false,
            kind,
            name,
            args,
            role,
        })
    }

    /// At `AGGREGATE`, after `DROP`.
    pub(super) fn parse_drop_aggregate(&mut self) -> Result<Statement, ParseError> {
        self.advance();
        let if_exists = self.consume_if_exists();
        let mut items = alloc::vec![self.aggregate_with_signature()?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            items.push(self.aggregate_with_signature()?);
        }
        let cascade = self.consume_cascade_or_restrict();
        Ok(Statement::DropAggregate {
            if_exists,
            items,
            cascade,
        })
    }
}
