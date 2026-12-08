//! A cast to a string or bit type of length 0 (`'a'::varchar(0)`, `CAST(b
//! AS bit(0))`) is refused in a client's statement with 22023 at the type's
//! name (matches PG18 behavior). Releases before 9.2.0 read such a cast as
//! the unbounded type, so it may sit in a logged statement or in text SPG
//! stored (a view, a CHECK, a default, a routine body); those still read
//! it, and only the text a client sends now is judged here.

use alloc::format;

use spg_sql::lexer::{self, Token};
use spg_sql::parser::ParseError;

/// Refuse the first zero-length cast in the client statement `sql`.
pub(crate) fn refuse(sql: &str, dialect: lexer::Dialect) -> Result<(), ParseError> {
    let Ok(tokens) = lexer::tokenize_with(sql, dialect) else {
        return Ok(());
    };
    for (i, t) in tokens.iter().enumerate() {
        if !matches!(t, Token::DoubleColon | Token::As) {
            continue;
        }
        if let Some((at, shown)) = zero_length_type(&tokens, i + 1) {
            return Err(ParseError {
                message: format!("length for type {shown} must be at least 1"),
                token_pos: at,
                body_pos: None,
            });
        }
    }
    Ok(())
}

/// The cast a blank-padded value `n` characters wide is written back with:
/// an empty one as the unbounded `bpchar`, which PostgreSQL reads, not as
/// a length of 0, which it refuses.
pub(crate) fn bpchar_of_width(n: usize) -> spg_sql::ast::CastTarget {
    let name = if n == 0 {
        alloc::string::String::from("bpchar")
    } else {
        format!("char({n})")
    };
    spg_sql::ast::CastTarget::Named(name)
}

/// The token a type name starting at `at` begins and the name PostgreSQL
/// gives it, when it is a string or bit type with `(0)` after it.
fn zero_length_type(tokens: &[Token], at: usize) -> Option<(usize, &'static str)> {
    let word = |k: usize| match tokens.get(k) {
        Some(Token::Ident(w)) => Some(w.as_str()),
        _ => None,
    };
    let mut k = at;
    if word(k).is_some_and(|w| w.eq_ignore_ascii_case("pg_catalog"))
        && matches!(tokens.get(k + 1), Some(Token::Dot))
    {
        k += 2;
    }
    let name = word(k)?.to_ascii_lowercase();
    let varying = word(k + 1).is_some_and(|w| w.eq_ignore_ascii_case("varying"));
    let shown = match (name.as_str(), varying) {
        ("varchar", false) | ("character", true) => "varchar",
        ("char" | "character" | "bpchar", false) => "char",
        ("bit", false) => "bit",
        ("varbit", false) | ("bit", true) => "varbit",
        _ => return None,
    };
    k += 1 + usize::from(varying);
    let zero = matches!(
        (tokens.get(k), tokens.get(k + 1), tokens.get(k + 2)),
        (
            Some(Token::LParen),
            Some(Token::Integer(0)),
            Some(Token::RParen)
        )
    );
    zero.then_some((at, shown))
}
