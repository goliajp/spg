//! A `U&'…'` literal, and the NUL an escape may decode to, which a
//! PostgreSQL text value cannot hold.

use alloc::string::String;

use super::{LexError, LexErrorKind, Token, peek_eq};

/// Lex a PG `U&'...'` Unicode string literal. `start` points at the opening quote. Decodes `\XXXX`
/// (4 hex), `\+XXXXXX` (6 hex), `\\` → backslash, `''` → quote; the default escape is `\`. (A
/// trailing `UESCAPE 'c'` clause and the `U&"..."` identifier form are separate follow-ups.)
/// Unless `keep_nul`, one an escape of which decodes to NUL is refused.
pub(super) fn lex_unicode_string(
    input: &str,
    start: usize,
    keep_nul: bool,
) -> Result<(Token, usize), LexError> {
    let (tok, consumed) = decode_unicode_string(input, start)?;
    if !keep_nul {
        refuse_nul(&tok, input, (start, start + consumed), false)?;
    }
    Ok((tok, consumed))
}

/// A PostgreSQL `E'…'` literal from its opening quote at `start`; unless
/// `keep_nul`, one an escape of which decodes to NUL is refused.
pub(super) fn lex_pg_escape_string(
    input: &str,
    start: usize,
    keep_nul: bool,
) -> Result<(Token, usize), LexError> {
    let (tok, consumed) = super::lex_escape_string(input, start, false, b'\'')?;
    if !keep_nul {
        refuse_nul(&tok, input, (start, start + consumed), true)?;
    }
    Ok((tok, consumed))
}

fn decode_unicode_string(input: &str, start: usize) -> Result<(Token, usize), LexError> {
    let bytes = input.as_bytes();
    debug_assert_eq!(bytes[start], b'\'');
    let hex_char = |hex: &str, pos: usize| -> Result<char, LexError> {
        u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or(LexError {
                kind: LexErrorKind::InvalidUnicodeEscape,
                pos,
            })
    };
    let mut i = start + 1;
    let mut s = String::new();
    loop {
        if i >= bytes.len() {
            return Err(LexError {
                kind: LexErrorKind::UnterminatedString,
                pos: start,
            });
        }
        let b = bytes[i];
        if b == b'\'' {
            if peek_eq(bytes, i + 1, b'\'') {
                s.push('\'');
                i += 2;
                continue;
            }
            i += 1;
            break;
        }
        if b == b'\\' {
            if peek_eq(bytes, i + 1, b'\\') {
                s.push('\\');
                i += 2;
                continue;
            }
            let (lo, hi) = if peek_eq(bytes, i + 1, b'+') {
                (i + 2, i + 8) // \+XXXXXX
            } else {
                (i + 1, i + 5) // \XXXX
            };
            if hi > bytes.len() || !input.is_char_boundary(lo) || !input.is_char_boundary(hi) {
                return Err(LexError {
                    kind: LexErrorKind::InvalidUnicodeEscape,
                    pos: i,
                });
            }
            s.push(hex_char(&input[lo..hi], i)?);
            i = hi;
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        s.push(ch);
        i += ch.len_utf8();
    }
    Ok((Token::String(s), i - start))
}

/// PostgreSQL's refusal of a string literal, `input[from..to]` from its
/// opening quote, whose escapes decode to NUL: a Unicode escape is an
/// invalid escape value (in an `E'…'`, named as written), a byte escape an
/// invalid byte sequence.
fn refuse_nul(
    tok: &Token,
    input: &str,
    (from, to): (usize, usize),
    escape_string: bool,
) -> Result<(), LexError> {
    if !matches!(tok, Token::String(s) if s.contains('\0')) {
        return Ok(());
    }
    let b = &input.as_bytes()[..to];
    let zeros = |at: usize, n: usize| {
        b.get(at..at + n)
            .is_some_and(|d| d.iter().all(|c| *c == b'0'))
    };
    let mut i = from;
    while i < to {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        let zero = match (escape_string, b.get(i + 1)) {
            (_, Some(b'\\')) => {
                i += 2;
                continue;
            }
            (true, Some(b'u')) => zeros(i + 2, 4).then_some(6),
            (true, Some(b'U')) => zeros(i + 2, 8).then_some(10),
            (true, _) => None,
            (false, Some(b'+')) => zeros(i + 2, 6).then_some(8),
            (false, _) => zeros(i + 1, 4).then_some(5),
        };
        if let Some(len) = zero {
            let written = escape_string.then(|| String::from(&input[i..i + len]));
            return Err(LexError {
                kind: LexErrorKind::InvalidUnicodeEscapeValue(written),
                pos: i,
            });
        }
        i += if escape_string { 2 } else { 1 };
    }
    Err(LexError {
        kind: LexErrorKind::InvalidByteSequence(0),
        pos: from,
    })
}

#[cfg(test)]
mod tests {
    use crate::lexer::{Dialect, LexErrorKind, Token, tokenize, tokenize_stored, tokenize_with};

    fn first_string(tokens: &[Token]) -> Option<&str> {
        tokens.iter().find_map(|t| match t {
            Token::String(s) => Some(s.as_str()),
            _ => None,
        })
    }

    #[test]
    fn a_nul_escape_is_refused_on_postgres_kept_in_stored_text_and_in_mysql() {
        let pg = tokenize("SELECT E'a\\0b'").unwrap_err();
        assert_eq!(pg.kind, LexErrorKind::InvalidByteSequence(0));
        let pg = tokenize("SELECT U&'\\0000'").unwrap_err();
        assert_eq!(pg.kind, LexErrorKind::InvalidUnicodeEscapeValue(None));
        let stored = tokenize_stored("SELECT E'a\\0b', U&'\\0000'").unwrap();
        assert_eq!(first_string(&stored), Some("a\0b"));
        let mysql = Dialect {
            backslash_escapes: true,
            double_quoted_identifiers: false,
            speaks_mysql: true,
            older_release: false,
        };
        for sql in ["SELECT 'a\\0b'", "SELECT E'a\\0b'"] {
            let tokens = tokenize_with(sql, mysql).unwrap();
            assert_eq!(first_string(&tokens), Some("a\0b"), "{sql}");
        }
    }
}
