//! A PL/pgSQL body (the text between the dollar quotes) parsed as its
//! `BEGIN … END` block, by `CREATE FUNCTION`, `DO`, or a routine as it runs.

use alloc::boxed::Box;
use alloc::string::{String, ToString};

use super::older_calls::NeedleFirst;
use super::{ParseError, Parser, Token, lexer, shape_lex_error, shape_syntax_error};
use crate::ast::PlPgSqlBlock;

/// A stored PL/pgSQL body as its `BEGIN … END` block. A body that does not
/// parse is kept as raw text by the caller, and refused when the routine runs.
///
/// # Errors
/// PostgreSQL's lexical or syntax error, placed in the body.
pub fn parse_function_body(body: &str) -> Result<PlPgSqlBlock, ParseError> {
    parse_plpgsql_body(body, true, &[], (false, false)).map(|(block, _)| block)
}

/// [`parse_function_body`] for a body read as it runs, each bare type name
/// `types` lists read in the schema paired with it.
///
/// # Errors
/// As [`parse_function_body`].
pub fn parse_function_body_reading(
    body: &str,
    types: &[(String, String)],
) -> Result<PlPgSqlBlock, ParseError> {
    parse_plpgsql_body(body, true, types, (false, false)).map(|(block, _)| block)
}

impl Parser {
    /// Splice a `SELECT` in front of the projection at the current token
    /// (PERFORM's, RETURN QUERY's), the body's offsets and lines moved with
    /// the tokens so a later statement's text still starts where it does.
    pub(super) fn splice_select(&mut self) {
        self.tokens.insert(self.pos, Token::Select);
        if let Some((_, offsets)) = self.body_src.as_mut()
            && let Some(&at) = offsets.get(self.pos)
        {
            offsets.insert(self.pos, at);
        }
        if let Some(n) = self.needle_first.as_mut() {
            n.spliced(self.pos);
        }
        if let Some(&line) = self.body_lines.get(self.pos) {
            self.body_lines.insert(self.pos, line);
        }
    }

    /// A body this statement carries, read as the statement reads its own
    /// type names and collations.
    pub(super) fn plpgsql_body(&self, body: &str) -> Result<PlPgSqlBlock, ParseError> {
        parse_plpgsql_body(
            body,
            self.left_collations.is_none(),
            &self.shadowed_types,
            (self.older_release, false),
        )
        .map(|(block, _)| block)
    }
}

/// With `needle_first`, read by the rule of `older_calls`, whose notes come
/// with the block.
pub(crate) fn parse_plpgsql_body(
    body: &str,
    stored: bool,
    types: &[(String, String)],
    (older_release, needle_first): (bool, bool),
) -> Result<(PlPgSqlBlock, Option<Box<NeedleFirst>>), ParseError> {
    // Use the regular lexer on the body text. The trailing
    // `END;` may or may not have a semicolon; the lexer treats
    // both forms identically.
    //
    // 9.0.0 (N17) — with offsets, so an error inside the body can say
    // WHERE inside the body. The body's token indices mean nothing to
    // the outer statement; its byte offsets, added to where the body
    // starts, are what PostgreSQL's caret points at.
    let lexer::Lexed {
        tokens,
        offsets,
        ends,
        ..
    } = lexer::tokenize_reading(body, lexer::Dialect::PG, stored).map_err(|e| ParseError {
        body_pos: u32::try_from(e.pos).ok(),
        ..shape_lex_error(&e, body, true)
    })?;
    let mut parser = Parser::new(tokens).with_body_lines(body, &offsets);
    parser.body_src = Some((body.to_string(), offsets.clone()));
    parser.shadowed_types = types.to_vec();
    parser.older_release = older_release;
    parser.needle_first = needle_first.then(|| Box::new(NeedleFirst::new(body, &offsets, ends)));
    let block = parser.parse_plpgsql_block().map_err(|e| {
        // Shaped against the BODY's own text, so `syntax error at or
        // near "<token>"` names a token of the body and not the
        // dollar-quoted string that carries it.
        let mut e = shape_syntax_error(e, body, &offsets);
        // An index past the last token is "end of input", which is where
        // PostgreSQL points for that message too.
        let byte = offsets
            .get(e.token_pos)
            .copied()
            .unwrap_or_else(|| body.len());
        e.body_pos = Some(u32::try_from(byte).unwrap_or(u32::MAX));
        e
    })?;
    Ok((block, parser.needle_first))
}
