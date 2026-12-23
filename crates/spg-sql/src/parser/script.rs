//! Statements separated by `;` — a `LANGUAGE sql` function's body.

use alloc::{boxed::Box, string::String, vec::Vec};

use super::older_calls::NeedleFirst;
use super::{ParseError, Parser, shape_lex_error, shape_syntax_error};
use crate::ast::Statement;
use crate::lexer::{self, Token};

/// Every statement of `input`, in order. PG string semantics, read as a
/// client's statements are (see [`super::parse_statement`]).
///
/// # Errors
/// PostgreSQL's lexical error, or its syntax-error sentence for the first
/// statement that does not parse.
pub fn parse_statements(input: &str) -> Result<Vec<Statement>, ParseError> {
    parse_all(input, false, &[], false).map(|(all, _)| all)
}

/// [`parse_statements`] for a body SPG stored (see
/// [`super::parse_stored_statement`]): a MySQL or SPG collation spelling
/// in it is left to the engine, and a NUL a string escape makes is kept.
///
/// # Errors
/// As [`parse_statements`].
pub fn parse_stored_statements(input: &str) -> Result<Vec<Statement>, ParseError> {
    parse_all(input, true, &[], false).map(|(all, _)| all)
}

/// [`parse_stored_statements`] for a body read as it runs, each bare type
/// name `types` lists read as the type of that name in the schema paired
/// with it (see [`super::parse_stored_statement_reading`]).
///
/// # Errors
/// As [`parse_statements`].
pub fn parse_stored_statements_reading(
    input: &str,
    types: &[(String, String)],
) -> Result<Vec<Statement>, ParseError> {
    parse_all(input, true, types, false).map(|(all, _)| all)
}

/// With `needle_first`, read by the rule of `older_calls`, whose notes come
/// with the statements.
pub(crate) fn parse_all(
    input: &str,
    stored: bool,
    types: &[(String, String)],
    needle_first: bool,
) -> Result<(Vec<Statement>, Option<Box<NeedleFirst>>), ParseError> {
    let lexer::Lexed {
        tokens,
        offsets,
        ends,
        merges,
    } = lexer::tokenize_reading(input, lexer::Dialect::PG, stored)
        .map_err(|e| shape_lex_error(&e, input, false))?;
    let mut p = Parser::new_with_dialect(tokens, false)
        .with_source(input, &offsets)
        .with_merges(merges);
    if stored {
        p.left_collations = None;
    }
    p.shadowed_types = types.to_vec();
    p.needle_first = needle_first.then(|| Box::new(NeedleFirst::new(input, &offsets, ends)));
    let all = (|| {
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
    .map_err(|e: ParseError| shape_syntax_error(e, input, &offsets))?;
    Ok((all, p.needle_first))
}
