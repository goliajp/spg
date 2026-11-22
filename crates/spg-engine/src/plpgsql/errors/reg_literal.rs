//! A reg* literal in a query PL/pgSQL parses: where PostgreSQL points a
//! name it cannot read (`'a b'::regclass`).

/// Where the first string literal cast to a reg* type stands in `query`.
pub(super) fn position(query: &str) -> Option<usize> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(query, spg_sql::lexer::Dialect::PG).ok()?;
    let reg = |w: &[Token]| matches!(w, [Token::String(_), Token::DoubleColon, Token::Ident(t)] if t.to_ascii_lowercase().starts_with("reg"));
    let i = tokens.windows(3).position(reg)?;
    Some(query[..*offsets.get(i)?].chars().count() + 1)
}

/// Whether `main` is a reg* input's refusal of a name it cannot read.
pub(super) fn refused(main: &str) -> bool {
    main == "invalid name syntax" || main.starts_with("improper ")
}
