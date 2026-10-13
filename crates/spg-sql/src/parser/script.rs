//! Statements separated by `;` — a `LANGUAGE sql` function's body.

use alloc::vec::Vec;

use super::{ParseError, Parser, shape_lex_error, shape_syntax_error};
use crate::ast::Statement;
use crate::lexer::{self, Token};

/// Every statement of `input`, in order. PG string semantics.
///
/// # Errors
/// PostgreSQL's syntax-error sentence for the first statement that does
/// not parse.
pub fn parse_statements(input: &str) -> Result<Vec<Statement>, ParseError> {
    let (tokens, offsets, merges) = lexer::tokenize_with_merges(input, lexer::Dialect::PG)
        .map_err(|e| shape_lex_error(&e, input, false))?;
    let mut p = Parser::new_with_dialect(tokens, false)
        .with_source(input, &offsets)
        .with_merges(merges);
    (|| {
        let mut out = Vec::new();
        loop {
            while matches!(p.peek(), Token::Semicolon) {
                p.advance();
            }
            if matches!(p.peek(), Token::Eof) {
                return Ok(out);
            }
            out.push(p.parse_one_statement()?);
            if !matches!(p.peek(), Token::Semicolon) {
                p.expect_eof()?;
                return Ok(out);
            }
        }
    })()
    .map_err(|e: ParseError| shape_syntax_error(e, input, &offsets))
}
