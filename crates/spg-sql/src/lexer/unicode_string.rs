//! PostgreSQL Unicode-escaped strings and quoted names.

use alloc::string::{String, ToString};

use super::{Dialect, LexError, LexErrorKind, Token, lex_quoted, peek_eq, skip_block_comment};

/// The Unicode escape is read after the quoted body, before decoding that body.
pub(super) fn lex_unicode_string(
    input: &str,
    start: usize,
    dialect: Dialect,
    keep_nul: bool,
) -> Result<(Token, usize), LexError> {
    let quote = input.as_bytes()[start];
    let ident = quote == b'"';
    let (_, quoted_len) = lex_quoted(input, start, quote, ident)?;
    let quoted_end = start + quoted_len;
    let (escape, end) = if dialect.speaks_mysql {
        (b'\\', quoted_end)
    } else {
        escape_clause(input, quoted_end, keep_nul || dialect.older_release)?
    };
    let keep_nul = keep_nul && !ident && end == quoted_end;
    let text =
        decode(input, start + 1, quoted_end - 1, quote, escape, keep_nul).map_err(|mut e| {
            if !dialect.speaks_mysql && e.kind == LexErrorKind::InvalidUnicodeEscape {
                e.kind = LexErrorKind::MalformedUnicodeStringEscape;
            }
            e
        })?;
    let token = if ident {
        if text.is_empty() {
            return Err(LexError {
                kind: LexErrorKind::ZeroLengthDelimitedIdent,
                pos: start - 2,
            });
        }
        Token::QuotedIdent(text)
    } else {
        Token::String(text)
    };
    Ok((token, end - start))
}

fn escape_clause(input: &str, end: usize, stored: bool) -> Result<(u8, usize), LexError> {
    let keyword = skip_trivia(input, end)?;
    let rest = &input[keyword..];
    let word = rest
        .split(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' && c != '$')
        .next()
        .expect("split always has a first item");
    if !word.eq_ignore_ascii_case("uescape") {
        return Ok((b'\\', end));
    }
    let start = skip_trivia(input, keyword + word.len())?;
    if !peek_eq(input.as_bytes(), start, b'\'') {
        // an old stored SELECT may have used uescape as a bare alias
        if stored {
            return Ok((b'\\', end));
        }
        let rest = &input[start..];
        let token = rest
            .split_once(|c: char| !c.is_alphanumeric() && c != '_')
            .map_or(rest, |(word, _)| word);
        let token = if token.is_empty() {
            rest.chars().next().map_or(String::new(), |c| c.to_string())
        } else {
            token.to_string()
        };
        return Err(LexError {
            kind: LexErrorKind::ExpectedUnicodeEscapeString(token),
            pos: start,
        });
    }
    let (Token::String(text), len) = lex_quoted(input, start, b'\'', false)? else {
        unreachable!("single quoted string")
    };
    if let [escape] = text.as_bytes()
        && !escape.is_ascii_hexdigit()
        && !escape.is_ascii_whitespace()
        && !matches!(escape, b'+' | b'\'' | b'"' | 0x0b)
    {
        return Ok((*escape, start + len));
    }
    Err(LexError {
        kind: LexErrorKind::InvalidUnicodeEscapeCharacter(input[start..start + len].into()),
        pos: start,
    })
}

fn skip_trivia(input: &str, mut i: usize) -> Result<usize, LexError> {
    loop {
        let rest = input[i..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        i = input.len() - rest.len();
        if let Some(comment) = rest.strip_prefix("--") {
            i = comment.find('\n').map_or(input.len(), |n| i + 2 + n);
        } else if rest.starts_with("/*") && !rest.starts_with("/*!") {
            i = skip_block_comment(input.as_bytes(), i, !rest.starts_with("/*+"))?;
        } else {
            return Ok(i);
        }
    }
}

fn decode(
    input: &str,
    start: usize,
    end: usize,
    quote: u8,
    escape: u8,
    keep_nul: bool,
) -> Result<String, LexError> {
    let mut out = String::new();
    let mut i = start;
    while i < end {
        let byte = input.as_bytes()[i];
        if byte == quote || (byte == escape && peek_eq(input.as_bytes(), i + 1, escape)) {
            out.push(char::from(byte));
            i += 2;
        } else if byte == escape {
            let (ch, next) = code_point(&input[..end], i, escape, keep_nul)?;
            out.push(ch);
            i = next;
        } else {
            let ch = input[i..].chars().next().expect("UTF-8 boundary");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Ok(out)
}

fn code_point(
    input: &str,
    start: usize,
    escape: u8,
    keep_nul: bool,
) -> Result<(char, usize), LexError> {
    let invalid = || LexError {
        kind: LexErrorKind::InvalidUnicodeEscapeValue(None),
        pos: start,
    };
    let (mut value, mut end) = hex_value(input, start)?;
    if (0xd800..=0xdbff).contains(&value) && peek_eq(input.as_bytes(), end, escape) {
        let (low, next) = hex_value(input, end)?;
        if (0xdc00..=0xdfff).contains(&low) {
            value = 0x10000 + ((value - 0xd800) << 10) + (low - 0xdc00);
            end = next;
        }
    }
    let ch = char::from_u32(value)
        .filter(|&c| c != '\0' || keep_nul)
        .ok_or_else(invalid)?;
    Ok((ch, end))
}

fn hex_value(input: &str, start: usize) -> Result<(u32, usize), LexError> {
    let (first, end) = if peek_eq(input.as_bytes(), start + 1, b'+') {
        (start + 2, start + 8)
    } else {
        (start + 1, start + 5)
    };
    input
        .get(first..end)
        .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .map(|value| (value, end))
        .ok_or(LexError {
            kind: LexErrorKind::InvalidUnicodeEscape,
            pos: start,
        })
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
        refuse_escape_string_nul(&tok, input, (start, start + consumed))?;
    }
    Ok((tok, consumed))
}

/// In an E string, a Unicode NUL names its escape and a byte NUL is an invalid byte.
fn refuse_escape_string_nul(
    tok: &Token,
    input: &str,
    (from, to): (usize, usize),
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
        let len = match b.get(i + 1) {
            Some(b'u') if zeros(i + 2, 4) => Some(6),
            Some(b'U') if zeros(i + 2, 8) => Some(10),
            _ => None,
        };
        if let Some(len) = len {
            let written = String::from(&input[i..i + len]);
            return Err(LexError {
                kind: LexErrorKind::InvalidUnicodeEscapeValue(Some(written)),
                pos: i,
            });
        }
        i += 2;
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
