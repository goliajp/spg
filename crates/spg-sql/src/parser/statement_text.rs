use alloc::{string::String, vec::Vec};

use super::{
    ParseError, Parser, Statement, Token, lexer, shape_lex_error, shape_syntax_error, truncate,
};

/// [`super::parse_statement_with`], with any diagnostics produced by parsing.
pub fn parse_statement_noting(
    input: &str,
    dialect: lexer::Dialect,
) -> Result<(Statement, Vec<String>), ParseError> {
    parse_noting(input, dialect, false)
}

/// Parses fresh read-only SQL with its diagnostics. Scalar aggregate syntax
/// may carry provenance that is unavailable in saved catalog SQL.
///
/// # Errors
/// Returns the same lexical and syntax errors as [`parse_statement_noting`].
pub fn parse_readonly_noting(
    input: &str,
    dialect: lexer::Dialect,
) -> Result<(Statement, Vec<String>), ParseError> {
    parse_noting(input, dialect, !dialect.speaks_mysql)
}

fn parse_noting(
    input: &str,
    dialect: lexer::Dialect,
    readonly_input: bool,
) -> Result<(Statement, Vec<String>), ParseError> {
    let (mut tokens, offsets, merges) = lexer::tokenize_with_merges(input, dialect)
        .map_err(|e| shape_lex_error(&e, input, false))?;
    let notices = truncate::identifiers(&mut tokens, dialect.speaks_mysql);
    let mut p = Parser::new_with_dialect(tokens, dialect.speaks_mysql)
        .with_source(input, &offsets)
        .with_merges(merges);
    p.older_release = dialect.older_release;
    p.notices = notices;
    p.readonly_input = readonly_input;
    let stmt = (|| {
        let stmt = p.parse_one_statement()?;
        if matches!(p.peek(), Token::Semicolon) {
            p.advance();
        }
        p.expect_eof()?;
        Ok(stmt)
    })()
    .map_err(|e: ParseError| shape_syntax_error(e, input, &offsets))?;
    let mut stmt = stmt;
    if p.precision_warned {
        super::timestamp_precision::place_precision_warnings(&mut stmt, input, &offsets);
    }
    Ok((stmt, p.notices))
}
