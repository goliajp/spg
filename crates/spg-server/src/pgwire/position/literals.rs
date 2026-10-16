//! Where a string literal and the type it is cast to sit in the text.

/// The 1-based position of the string literal cast to a reg* type
/// (`'…'::regoperator`) that reads `named`, else of the first.
pub(super) fn reg_cast_literal_position(sql: &str, named: &str) -> Option<usize> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG).ok()?;
    let cast = |w: &[Token], pick: &dyn Fn(&str) -> bool| matches!(w, [Token::String(s), Token::DoubleColon, Token::Ident(t)] if t.starts_with("reg") && pick(s));
    let i = (tokens.windows(3).position(|w| cast(w, &|s| s == named)))
        .or_else(|| tokens.windows(3).position(|w| cast(w, &|_| true)))?;
    let off = *offsets.get(i)?;
    sql.is_char_boundary(off)
        .then(|| sql[..off].chars().count() + 1)
}

/// The ways a cast target PostgreSQL names `to` may be written after `::`.
pub(super) fn cast_spellings(to: &str) -> Vec<&str> {
    // an array target is written as its element's name and `[]`
    let to = to.strip_suffix("[]").unwrap_or(to);
    let more: &[&str] = match to {
        "integer" => &["int4", "int"],
        "bigint" => &["int8"],
        "smallint" => &["int2"],
        "boolean" => &["bool"],
        "real" => &["float4"],
        "double precision" => &["float8", "float", "double"],
        "numeric" => &["decimal"],
        "timestamp without time zone" => &["timestamp"],
        "timestamp with time zone" => &["timestamptz", "timestamp"],
        "time without time zone" => &["time"],
        "time with time zone" => &["timetz", "time"],
        "bit varying" => &["varbit", "bit"],
        _ => &[],
    };
    core::iter::once(to).chain(more.iter().copied()).collect()
}

/// Whether the literal at the 1-based `at` is cast with `::` to a type
/// other than `to`.
pub(super) fn cast_elsewhere(sql: &str, at: usize, to: &str) -> bool {
    use spg_sql::lexer::Token;
    let Ok((tokens, offsets)) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG)
    else {
        return false;
    };
    let Some(i) = offsets
        .iter()
        .position(|&o| sql.is_char_boundary(o) && sql[..o].chars().count() + 1 == at)
    else {
        return false;
    };
    match tokens.get(i + 1..) {
        // a qualified name is left alone
        Some([Token::DoubleColon, Token::Ident(t), rest @ ..])
            if !matches!(rest.first(), Some(Token::Dot)) =>
        {
            !cast_spellings(to).iter().any(|s| s.eq_ignore_ascii_case(t))
        }
        _ => false,
    }
}
