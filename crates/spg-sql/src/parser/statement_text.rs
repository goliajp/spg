use alloc::{string::String, vec::Vec};

use super::{
    Expr, ParseError, Parser, Statement, Token, lexer, shape_lex_error, shape_syntax_error,
    truncate,
};

/// [`super::parse_statement_with`], with any diagnostics produced by parsing.
pub fn parse_statement_noting(
    input: &str,
    dialect: lexer::Dialect,
) -> Result<(Statement, Vec<String>), ParseError> {
    parse_noting(input, dialect, false, &[])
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
    parse_noting(input, dialect, !dialect.speaks_mysql, &[])
}

/// [`parse_statement_noting`], or with `readonly` [`parse_readonly_noting`],
/// leaving each name in `collations` to the engine where the parser refuses
/// MySQL's and SPG's collation spellings on PostgreSQL's wire: one a user
/// made a collation under, or one over an operand whose type takes none,
/// which is refused for its type first.
///
/// # Errors
/// Returns the same lexical and syntax errors as [`parse_statement_noting`].
pub fn parse_noting_leaving_collations(
    input: &str,
    dialect: lexer::Dialect,
    readonly: bool,
    collations: &[String],
) -> Result<(Statement, Vec<String>), ParseError> {
    parse_noting(
        input,
        dialect,
        readonly && !dialect.speaks_mysql,
        collations,
    )
}

fn parse_noting(
    input: &str,
    dialect: lexer::Dialect,
    readonly_input: bool,
    collations: &[String],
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
    p.left_collations = collations.to_vec();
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

/// v7.9.30 — parse a single expression (no trailing junk). Used by the engine to re-hydrate stored
/// partial-index / unique-index predicates from their canonical Display form. The same Pratt parser
/// the statement path uses; this entry point just skips the statement dispatch.
pub fn parse_expression(input: &str) -> Result<Expr, ParseError> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(input, lexer::Dialect::PG)
        .map_err(|e| shape_lex_error(&e, input, false))?;
    let mut p = Parser::new(tokens);
    p.stored_text = true;
    let expr = p
        .parse_expr(0)
        .and_then(|e| p.expect_eof().map(|()| e))
        .map_err(|e| shape_syntax_error(e, input, &offsets))?;
    Ok(expr)
}
