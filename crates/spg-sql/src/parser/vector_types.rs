//! pgvector's types as a column or a cast names them: `vector`, `halfvec`,
//! each with an optional dimension count of 1 to 16000, refused in
//! pgvector's words outside it; SPG's own `vector(n) USING SQ8 | HALF`; and
//! the bare `[1, 2]` literal.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser, extract_numeric_literal};
use crate::ast::{CastTarget, ColumnTypeName, Expr, Literal, VecEncoding};
use crate::lexer::Token;

const MAX_DIM: i64 = 16000;

impl Parser {
    /// `vector` or `halfvec` just read as a column's type, and its
    /// dimension count; a bare one takes vectors of any dimension (0).
    pub(super) fn parse_vector_column_type(
        &mut self,
        ty: &str,
    ) -> Result<ColumnTypeName, ParseError> {
        let dim = self.parse_vector_dim(ty)?;
        let encoding = if ty == "halfvec" {
            VecEncoding::F16
        } else if dim > 0 {
            self.parse_optional_vector_encoding()?
        } else {
            VecEncoding::F32
        };
        Ok(ColumnTypeName::Vector { dim, encoding })
    }

    /// `vector` or `halfvec` just read as a cast's target.
    pub(super) fn parse_vector_cast_target(&mut self, ty: &str) -> Result<CastTarget, ParseError> {
        Ok(match self.parse_vector_dim(ty)? {
            0 if ty == "vector" => CastTarget::Vector,
            0 => CastTarget::Named(String::from(ty)),
            dim => CastTarget::Named(format!("{ty}({dim})")),
        })
    }

    /// The optional `(n)` after the type name just read, 0 where none is.
    fn parse_vector_dim(&mut self, ty: &str) -> Result<u32, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Ok(0);
        }
        let at = self.consumed_pos();
        self.advance();
        let negative = matches!(self.peek(), Token::Minus);
        if negative {
            self.advance();
        }
        let n = match self.advance() {
            Token::Integer(n) => {
                if negative {
                    -n
                } else {
                    n
                }
            }
            other => {
                let shown = match other {
                    Token::Numeric(n) => n,
                    Token::Float(f) => format!("{f}"),
                    other => format!("{other:?}"),
                };
                return Err(ParseError {
                    message: format!("invalid input syntax for type integer: \"{shown}\""),
                    token_pos: at,
                    body_pos: None,
                });
            }
        };
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!(
                "expected ')' after {ty} dimensions, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let refused = |message: String| ParseError {
            message,
            token_pos: at,
            body_pos: None,
        };
        if n < 1 {
            return Err(refused(format!(
                "dimensions for type {ty} must be at least 1"
            )));
        }
        if n > MAX_DIM {
            return Err(refused(format!(
                "dimensions for type {ty} cannot exceed {MAX_DIM}"
            )));
        }
        Ok(u32::try_from(n).expect("at most 16000"))
    }

    /// v6.0.1: parse the optional `USING <encoding>` clause that
    /// follows `VECTOR(N)` in a column definition. Missing clause
    /// → `VecEncoding::F32` (pre-v6 default). Unknown encoding
    /// ident → `ParseError` listing the encodings recognised today.
    fn parse_optional_vector_encoding(&mut self) -> Result<VecEncoding, ParseError> {
        if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("using")) {
            return Ok(VecEncoding::F32);
        }
        // v7.13.2 — mailrs round-6 S6: `USING` after a vector type
        // overlaps with `ALTER COLUMN TYPE … USING <expr>`. Only
        // consume the token when the very next token is a known
        // vector-encoding keyword (SQ8 / HALF). Otherwise leave
        // `USING` for the caller — it's the rewrite-expression form.
        let n1 = self.tokens.get(self.pos + 1);
        let next_is_encoding = matches!(
            n1,
            Some(Token::Ident(s))
                if s.eq_ignore_ascii_case("sq8") || s.eq_ignore_ascii_case("half")
        );
        if !next_is_encoding {
            return Ok(VecEncoding::F32);
        }
        self.advance();
        let enc_ident = match self.advance() {
            Token::Ident(s) => s,
            other => {
                return Err(self.err(format!(
                    "expected vector encoding after USING, got {other:?}"
                )));
            }
        };
        match enc_ident.to_ascii_lowercase().as_str() {
            "sq8" => Ok(VecEncoding::Sq8),
            // v6.0.3: `HALF` (pgvector convention) selects IEEE-754
            // binary16 per-element storage.
            "half" => Ok(VecEncoding::F16),
            other => Err(self.err(format!(
                "unknown vector encoding {other:?}; supported: SQ8, HALF"
            ))),
        }
    }

    pub(super) fn parse_vector_literal_body(&mut self) -> Result<Expr, ParseError> {
        let mut elems = Vec::new();
        if matches!(self.peek(), Token::RBracket) {
            self.advance();
            return Ok(Expr::Literal(Literal::Vector(elems)));
        }
        loop {
            let e = self.parse_expr(0)?;
            let x = extract_numeric_literal(&e).ok_or_else(|| ParseError {
                message: format!("vector element must be a numeric literal, got {e:?}"),
                token_pos: self.pos,
                body_pos: None,
            })?;
            elems.push(x);
            match self.peek() {
                Token::Comma => {
                    self.advance();
                }
                Token::RBracket => {
                    self.advance();
                    break;
                }
                other => {
                    return Err(self.err(format!("expected ',' or ']' in vector, got {other:?}")));
                }
            }
        }
        Ok(Expr::Literal(Literal::Vector(elems)))
    }
}
