//! The options a sequence takes — `CREATE SEQUENCE`'s, `ALTER SEQUENCE`'s
//! and an identity column's.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::lexer::Token;

impl Parser {
    /// `[( [SEQUENCE NAME name] options… )]` after `AS IDENTITY`.
    pub(super) fn parse_identity_sequence_options(
        &mut self,
    ) -> Result<(Option<String>, crate::ast::SequenceOptions), ParseError> {
        let mut name = None;
        let mut opts = crate::ast::SequenceOptions::default();
        if !matches!(self.peek(), Token::LParen) {
            return Ok((name, opts));
        }
        self.advance();
        loop {
            match self.peek() {
                Token::RParen => {
                    self.advance();
                    return Ok((name, opts));
                }
                Token::Ident(s) if s.eq_ignore_ascii_case("sequence") => {
                    self.advance();
                    self.expect_keyword_ident("name")?;
                    let (key, _) = self.expect_relation_ref()?;
                    name = Some(key);
                }
                _ => {
                    let more = self.parse_sequence_options(false)?;
                    if more == crate::ast::SequenceOptions::default() {
                        return Err(self.err(alloc::format!(
                            "expected a sequence option or ')' after AS IDENTITY (, got {:?}",
                            self.peek()
                        )));
                    }
                    opts.increment = more.increment.or(opts.increment);
                    opts.min_value = more.min_value.or(opts.min_value);
                    opts.max_value = more.max_value.or(opts.max_value);
                    opts.start = more.start.or(opts.start);
                    opts.cache = more.cache.or(opts.cache);
                    opts.cycle = more.cycle.or(opts.cycle);
                }
            }
        }
    }

    pub(super) fn parse_sequence_options(
        &mut self,
        allow_restart: bool,
    ) -> Result<crate::ast::SequenceOptions, ParseError> {
        use crate::ast::{SeqBound, SequenceOptions, SequenceOwnedBy};
        let mut opts = SequenceOptions::default();
        #[allow(clippy::while_let_loop)]
        loop {
            // Match an ident; stop at any non-ident token (sentinel,
            // semicolon, end of statement).
            let kw_lc = match self.peek() {
                Token::Ident(s) | Token::QuotedIdent(s) => s.to_ascii_lowercase(),
                _ => break,
            };
            match kw_lc.as_str() {
                "increment" => {
                    self.advance();
                    // Optional BY.
                    if self.peek_is_by() {
                        self.advance();
                    }
                    opts.increment = Some(self.expect_signed_int()?);
                }
                "minvalue" => {
                    self.advance();
                    opts.min_value = Some(SeqBound::Value(self.expect_signed_int()?));
                }
                "maxvalue" => {
                    self.advance();
                    opts.max_value = Some(SeqBound::Value(self.expect_signed_int()?));
                }
                "no" => {
                    self.advance();
                    let what = self.expect_ident_like()?;
                    match what.to_ascii_lowercase().as_str() {
                        "minvalue" => opts.min_value = Some(SeqBound::NoBound),
                        "maxvalue" => opts.max_value = Some(SeqBound::NoBound),
                        "cycle" => opts.cycle = Some(false),
                        other => {
                            return Err(self.err(alloc::format!(
                                "expected MINVALUE / MAXVALUE / CYCLE after NO, got {other:?}"
                            )));
                        }
                    }
                }
                "start" => {
                    self.advance();
                    // Optional WITH.
                    if matches!(self.peek(), Token::Ident(s) | Token::QuotedIdent(s)
                        if s.eq_ignore_ascii_case("with"))
                    {
                        self.advance();
                    }
                    opts.start = Some(self.expect_signed_int()?);
                }
                "restart" if allow_restart => {
                    self.advance();
                    // Optional WITH n; bare RESTART means restart at START.
                    let mut with_val: Option<i64> = None;
                    if matches!(self.peek(), Token::Ident(s) | Token::QuotedIdent(s)
                        if s.eq_ignore_ascii_case("with"))
                    {
                        self.advance();
                        with_val = Some(self.expect_signed_int()?);
                    } else if matches!(self.peek(), Token::Integer(_) | Token::Minus) {
                        with_val = Some(self.expect_signed_int()?);
                    }
                    opts.restart = Some(with_val);
                }
                "cache" => {
                    self.advance();
                    opts.cache = Some(self.expect_signed_int()?);
                }
                "cycle" => {
                    self.advance();
                    opts.cycle = Some(true);
                }
                "owned" => {
                    self.advance();
                    match self.peek() {
                        Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("by") => {
                            self.advance();
                        }
                        other => {
                            return Err(
                                self.err(alloc::format!("expected BY after OWNED, got {other:?}"))
                            );
                        }
                    }
                    // OWNED BY {NONE | tab.col}. Read just one ident
                    // (NOT expect_ident_like which would auto-strip
                    // a schema prefix and consume the `.col` we need).
                    let first = match self.advance() {
                        Token::Ident(s) | Token::QuotedIdent(s) => s,
                        other => {
                            return Err(self.err(alloc::format!(
                                "expected identifier or NONE after OWNED BY, got {other:?}"
                            )));
                        }
                    };
                    if first.eq_ignore_ascii_case("none") {
                        opts.owned_by = Some(SequenceOwnedBy::None);
                    } else if matches!(self.peek(), Token::Dot) {
                        self.advance();
                        let second = match self.advance() {
                            Token::Ident(s) | Token::QuotedIdent(s) => s,
                            other => {
                                return Err(self.err(alloc::format!(
                                    "expected column name after OWNED BY {first}., got {other:?}"
                                )));
                            }
                        };
                        // v7.17 dump-compat fix — pg_dump emits
                        // OWNED BY clauses as
                        // `schema.table.column` (three segments).
                        // If a third `.<ident>` follows, treat the
                        // first ident as schema (drop it; SPG is
                        // single-schema) and the middle / last
                        // pair as table.column. Otherwise it's
                        // the two-segment form table.column.
                        if matches!(self.peek(), Token::Dot) {
                            self.advance();
                            let third = match self.advance() {
                                Token::Ident(s) | Token::QuotedIdent(s) => s,
                                other => {
                                    return Err(self.err(alloc::format!(
                                        "expected column name after OWNED BY {first}.{second}., got {other:?}"
                                    )));
                                }
                            };
                            // 9.0.2 (C9) — the schema is part of the
                            // table's identity. Discarding it made
                            // `OWNED BY sa.t.id` own `public.t`'s column.
                            opts.owned_by = Some(SequenceOwnedBy::Column {
                                table: if self.mysql_dialect {
                                    second
                                } else {
                                    crate::namespace::qualified_key(&first, &second)
                                },
                                column: third,
                            });
                        } else {
                            opts.owned_by = Some(SequenceOwnedBy::Column {
                                table: first,
                                column: second,
                            });
                        }
                    } else {
                        return Err(self.err(alloc::format!(
                            "expected table.column or NONE after OWNED BY, got {first:?}"
                        )));
                    }
                }
                _ => break,
            }
        }
        Ok(opts)
    }

    /// `AS type` of `CREATE SEQUENCE`. Another type is refused as
    /// PostgreSQL refuses it: one it has as not an integer type, at no
    /// position, and a name it has no type of at that name (18.6).
    pub(super) fn parse_sequence_data_type(
        &mut self,
    ) -> Result<crate::ast::SequenceDataType, ParseError> {
        let at = self.pos;
        let kw = self.expect_ident_like()?;
        match kw.to_ascii_lowercase().as_str() {
            "smallint" | "int2" => Ok(crate::ast::SequenceDataType::SmallInt),
            "integer" | "int" | "int4" => Ok(crate::ast::SequenceDataType::Int),
            "bigint" | "int8" => Ok(crate::ast::SequenceDataType::BigInt),
            other if NOT_INTEGERS.contains(&other) => {
                Err(self.err_at(at, String::from(NOT_AN_INTEGER_TYPE)))
            }
            _ => Err(self.err_at(at, alloc::format!("type \"{kw}\" does not exist"))),
        }
    }
}

/// The message for a sequence of a type that is not an integer one.
const NOT_AN_INTEGER_TYPE: &str = "sequence type must be smallint, integer, or bigint";

/// Built-in types that are not integers, by the names they are written with.
const NOT_INTEGERS: &[&str] = &[
    "text",
    "varchar",
    "character",
    "char",
    "bpchar",
    "name",
    "numeric",
    "decimal",
    "real",
    "float",
    "float4",
    "float8",
    "double",
    "boolean",
    "bool",
    "date",
    "time",
    "timetz",
    "timestamp",
    "timestamptz",
    "interval",
    "json",
    "jsonb",
    "uuid",
    "bytea",
    "money",
    "oid",
    "xml",
    "inet",
    "cidr",
    "macaddr",
    "bit",
    "varbit",
    "tsvector",
    "tsquery",
    "point",
    "regclass",
];
