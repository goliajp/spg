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
    if !may_close_a_zero(sql.as_bytes()) {
        return Ok(());
    }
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

/// Whether some `0` in `sql` may be the last character of an integer
/// token a `)` closes. A zero is spelled with a `0` last in every radix
/// (`0`, `00`, `0_0`, `0x0`) with no nonzero digit just before its
/// zeros, and only whitespace or a comment may stand
/// between it and the `)`; a comment, a non-ASCII character or a control
/// character after it is answered yes, so no statement the token scan
/// refuses is passed over.
fn may_close_a_zero(sql: &[u8]) -> bool {
    let mut from = 0;
    while let Some(at) = sql[from..].iter().position(|b| *b == b'0') {
        let zero = from + at;
        from = zero + 1;
        let next = sql[from..]
            .iter()
            .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
        let closes = match next {
            Some(b')' | b'/' | b'-' | b'#') => true,
            Some(b) => !(0x21..=0x7e).contains(b),
            None => false,
        };
        // a nonzero digit before the zeros makes the number nonzero
        if closes {
            let lead = sql[..zero].iter().rev().find(|b| !matches!(b, b'0' | b'_'));
            if !lead.is_some_and(|b| matches!(b, b'1'..=b'9')) {
                return true;
            }
        }
    }
    false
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

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(sql: &str) -> bool {
        let tokens = lexer::tokenize_with(sql, lexer::Dialect::PG);
        tokens.is_ok_and(|t| {
            t.iter().enumerate().any(|(i, x)| {
                matches!(x, Token::DoubleColon | Token::As) && zero_length_type(&t, i + 1).is_some()
            })
        })
    }

    #[test]
    fn the_prefilter_passes_every_statement_the_scan_refuses() {
        let refused_cases = [
            "SELECT 'a'::varchar(0)",
            "SELECT 'a'::varchar( 0 )",
            "SELECT 'a'::varchar(0\n)",
            "SELECT 'a'::varchar(0\t\r\n )",
            "SELECT 'a'::varchar(0 /* c */)",
            "SELECT 'a'::varchar(0/* c */)",
            "SELECT 'a'::varchar(0 -- c\n)",
            "SELECT 'a'::varchar(00)",
            "SELECT 'a'::varchar(0_0)",
            "SELECT 'a'::varchar(0x0)",
            "SELECT 'a'::varchar(0o0)",
            "SELECT B'1'::bit(0b0)",
            "SELECT 'a'::varchar(/* c */ 0 /* d /* e */ */ )",
            "SELECT CAST('a' AS bit varying(0))",
            "SELECT 'é'::char(0)",
        ];
        for sql in refused_cases {
            assert!(refused(sql), "the scan should refuse {sql:?}");
            assert!(
                may_close_a_zero(sql.as_bytes()),
                "prefilter skipped {sql:?}"
            );
        }
        // whatever the lexer makes of these, a refusal is never skipped
        for sql in [
            "SELECT 'a'::varchar(0\u{b})",
            "SELECT 'a'::varchar(0\u{c})",
            "SELECT 'a'::varchar(0\u{85})",
            "SELECT 'a'::varchar(0\u{a0})",
            "SELECT 'a'::varchar(0\u{3000})",
            "SELECT 'a'::varchar(0\0)",
            "SELECT 'a'::varchar(0 # c\n)",
            "SELECT 'a'::varchar(1_0)",
            "SELECT 'a'::varchar(0x10)",
            "SELECT 'a'::varchar(0xa0)",
            "SELECT 'a'::varchar(0b10)",
            "SELECT 'a'::varchar(10)",
        ] {
            assert!(
                !refused(sql) || may_close_a_zero(sql.as_bytes()),
                "prefilter skipped {sql:?}"
            );
        }
    }

    #[test]
    fn the_prefilter_skips_statements_without_a_closing_zero() {
        for sql in [
            "INSERT INTO t VALUES (1, 'x')",
            "INSERT INTO t VALUES (10, 1)",
            "SELECT 'a'::varchar(10)",
            "SELECT 'a'::varchar(1)",
            "SELECT 0 + 1",
            "SELECT 'a0b'",
            "SELECT 0, 1",
        ] {
            assert!(!refused(sql));
            assert!(
                !may_close_a_zero(sql.as_bytes()),
                "prefilter passed {sql:?}"
            );
        }
        // a zero a `)` closes outside a cast still takes the full scan
        assert!(may_close_a_zero(b"INSERT INTO t VALUES (1, 0)"));
        assert!(!refused("INSERT INTO t VALUES (1, 0)"));
    }
}
