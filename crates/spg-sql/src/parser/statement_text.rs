use alloc::{string::String, vec::Vec};

use super::{
    Expr, ParseError, Parser, Statement, Token, lexer, shape_lex_error, shape_syntax_error,
    truncate,
};

/// Parse exactly one statement, swallow an optional trailing `;`, and require
/// the token stream to end there. PG string semantics, read as a client's
/// statement is: a MySQL or SPG collation spelling and a string escape
/// decoding to NUL are refused, as PostgreSQL 18.6 refuses them.
///
/// # Errors
/// PostgreSQL's lexical or syntax error.
pub fn parse_statement(input: &str) -> Result<Statement, ParseError> {
    parse_noting(input, lexer::Dialect::PG, Reading::FRESH, false).map(|(stmt, _)| stmt)
}

/// [`parse_statement`] with each bare type name `types` lists read as the
/// type of that name in the schema paired with it: a client's text a
/// routine runs (EXECUTE), on the path of the moment it runs it.
///
/// # Errors
/// PostgreSQL's lexical or syntax error.
pub fn parse_statement_reading(
    input: &str,
    types: &[(String, String)],
) -> Result<Statement, ParseError> {
    let read = Reading {
        types,
        ..Reading::FRESH
    };
    parse_noting(input, lexer::Dialect::PG, read, false).map(|(stmt, _)| stmt)
}

/// [`parse_statement`] for text SPG stored (a view's, a rule's or a
/// routine's body), which was checked when it was stored: a MySQL or SPG
/// collation spelling in it names the collation a user made under that
/// name and is left to the engine, and a NUL a string escape decodes to,
/// which releases before 9.2.0 stored, is kept.
///
/// # Errors
/// PostgreSQL's lexical or syntax error.
pub fn parse_stored_statement(input: &str) -> Result<Statement, ParseError> {
    parse_stored_statement_reading(input, &[])
}

/// [`parse_stored_statement`] for a routine body read as it runs: each
/// bare type name `types` lists is read as the type of that name in the
/// schema paired with it, which the caller's search path finds ahead of
/// `pg_catalog`.
///
/// # Errors
/// PostgreSQL's lexical or syntax error.
pub fn parse_stored_statement_reading(
    input: &str,
    types: &[(String, String)],
) -> Result<Statement, ParseError> {
    let read = Reading {
        collations: None,
        types,
        ..Reading::FRESH
    };
    parse_noting(input, lexer::Dialect::PG, read, false).map(|(stmt, _)| stmt)
}

/// [`super::parse_statement_with`], with any diagnostics produced by parsing.
pub fn parse_statement_noting(
    input: &str,
    dialect: lexer::Dialect,
) -> Result<(Statement, Vec<String>), ParseError> {
    parse_noting(input, dialect, Reading::FRESH, false)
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
    let read = Reading {
        readonly: !dialect.speaks_mysql,
        ..Reading::FRESH
    };
    parse_noting(input, dialect, read, false)
}

/// [`parse_statement_noting`], or with `readonly` [`parse_readonly_noting`],
/// leaving each name in `collations` to the engine where the parser refuses
/// MySQL's and SPG's collation spellings on PostgreSQL's wire: one a user
/// made a collation under, or one over an operand whose type takes none,
/// which is refused for its type first. With `logged`, the statement is
/// one a log holds, read as stored text is: every collation spelling is
/// left, and a string escape decoding to NUL is kept.
///
/// # Errors
/// Returns the same lexical and syntax errors as [`parse_statement_noting`].
pub fn parse_noting_leaving_collations(
    input: &str,
    dialect: lexer::Dialect,
    (readonly, logged): (bool, bool),
    collations: &[String],
) -> Result<(Statement, Vec<String>), ParseError> {
    let read = Reading {
        readonly: readonly && !dialect.speaks_mysql,
        collations: (!logged).then_some(collations),
        ..Reading::FRESH
    };
    parse_noting(input, dialect, read, false)
}

/// How a statement's text is read.
#[derive(Clone, Copy)]
pub(super) struct Reading<'a> {
    pub(super) readonly: bool,
    /// The collation spellings left to the engine; `None` for every one, in
    /// text SPG stored or logged, which also keeps a NUL a string escape makes.
    pub(super) collations: Option<&'a [String]>,
    /// Each built-in type name a user type shadows on the session's search
    /// path, with that type's schema: a bare one is read as that type.
    pub(super) types: &'a [(String, String)],
}

impl Reading<'_> {
    pub(super) const FRESH: Self = Self {
        readonly: false,
        collations: Some(&[]),
        types: &[],
    };
}

/// With `placed`, the notices also carry each retyped column's precision warning as
/// [`super::retype_notice`] reads it.
pub(super) fn parse_noting(
    input: &str,
    dialect: lexer::Dialect,
    read: Reading<'_>,
    placed: bool,
) -> Result<(Statement, Vec<String>), ParseError> {
    let (mut tokens, offsets, merges) =
        lexer::tokenize_reading(input, dialect, read.collations.is_none())
            .map_err(|e| shape_lex_error(&e, input, false))?;
    let notices = truncate::identifiers(&mut tokens, dialect.speaks_mysql);
    let mut p = Parser::new_with_dialect(tokens, dialect.speaks_mysql)
        .with_source(input, &offsets)
        .with_merges(merges);
    p.older_release = dialect.older_release;
    p.notices = notices;
    p.readonly_input = read.readonly;
    p.left_collations = read.collations.map(<[String]>::to_vec);
    p.shadowed_types = read.types.to_vec();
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
    let mut notices = p.notices;
    if placed {
        super::timestamp_precision::retype_notices(
            &p.retype_warnings,
            input,
            &offsets,
            &mut notices,
        );
    }
    Ok((stmt, notices))
}

/// v7.9.30 — parse a single expression (no trailing junk). Used by the engine to re-hydrate stored
/// partial-index / unique-index predicates from their canonical Display form. The same Pratt parser
/// the statement path uses; this entry point just skips the statement dispatch.
pub fn parse_expression(input: &str) -> Result<Expr, ParseError> {
    // stored text: a NUL an older release kept in it reads back
    let (tokens, offsets, _) = lexer::tokenize_reading(input, lexer::Dialect::PG, true)
        .map_err(|e| shape_lex_error(&e, input, false))?;
    let mut p = Parser::new(tokens);
    p.stored_text = true;
    let expr = p
        .parse_expr(0)
        .and_then(|e| p.expect_eof().map(|()| e))
        .map_err(|e| shape_syntax_error(e, input, &offsets))?;
    Ok(expr)
}

/// One expression from `tokens`, which end in `Token::Eof`, read as a
/// client wrote it; `None` where they are not exactly one expression.
pub(crate) fn written_expression(tokens: Vec<Token>) -> Option<Expr> {
    let mut p = Parser::new(tokens);
    let expr = p.parse_expr(0).ok()?;
    p.expect_eof().ok()?;
    Some(expr)
}

impl Parser {
    /// Hand the parser the text it is parsing, for [`Parser::source_span`].
    pub(super) fn with_source(mut self, input: &str, offsets: &[usize]) -> Self {
        if self.mysql_dialect {
            self.src = Some((String::from(input), offsets.to_vec()));
        }
        self
    }

    /// v7.39.3 — the implicit-concatenation log from the lexer, so a
    /// merged literal can still be LABELLED by its first segment the way MySQL 9.7.2 labels it.
    pub(super) fn with_merges(mut self, merges: Vec<(usize, usize)>) -> Self {
        if self.mysql_dialect {
            self.merges = merges;
        }
        self
    }
}
