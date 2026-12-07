//! Names longer than PostgreSQL keeps.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::lexer::Token;

/// PostgreSQL keeps 63 bytes of a name (NAMEDATALEN - 1).
pub(super) const MAX_NAME_BYTES: usize = 63;

/// Cut each identifier longer than 63 bytes back to the last character
/// boundary within them, quoted or not, and return the NOTICE each cut
/// raises, in the order the names were written — PostgreSQL's lexer does
/// both. A MySQL name that long is refused instead, so MySQL's tokens are
/// left as they are.
pub(super) fn identifiers(tokens: &mut [Token], speaks_mysql: bool) -> Vec<String> {
    let mut notices = Vec::new();
    if speaks_mysql {
        return notices;
    }
    for t in tokens {
        if let Token::Ident(s) | Token::QuotedIdent(s) = t
            && s.len() > MAX_NAME_BYTES
        {
            let mut end = MAX_NAME_BYTES;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            notices.push(format!(
                "identifier \"{s}\" will be truncated to \"{}\"",
                &s[..end]
            ));
            s.truncate(end);
        }
    }
    notices
}

/// Could `sql` name an identifier longer than 63 bytes? A cheap look at the
/// text for a run of name characters, or a double-quoted run, that long;
/// single-quoted strings are skipped. A path that cannot pass the NOTICE on
/// asks this first and leaves the statement to one that can.
#[must_use]
pub fn may_name_long_identifier(sql: &[u8]) -> bool {
    let mut run = 0usize;
    let mut i = 0usize;
    while i < sql.len() {
        let b = sql[i];
        if b == b'\'' {
            run = 0;
            i += 1;
            while i < sql.len() && sql[i] != b'\'' {
                i += 1;
            }
        } else if b == b'"' {
            let start = i;
            i += 1;
            while i < sql.len() && sql[i] != b'"' {
                i += 1;
            }
            if i - start > MAX_NAME_BYTES + 1 {
                return true;
            }
            run = 0;
        } else if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80 {
            run += 1;
            if run > MAX_NAME_BYTES {
                return true;
            }
        } else {
            run = 0;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_seen_and_strings_are_not() {
        let long = "a".repeat(64);
        assert!(may_name_long_identifier(
            format!("SELECT {long}").as_bytes()
        ));
        assert!(may_name_long_identifier(
            format!("SELECT \"{long}\"").as_bytes()
        ));
        assert!(!may_name_long_identifier(
            format!("SELECT '{long}'").as_bytes()
        ));
        assert!(!may_name_long_identifier("a".repeat(63).as_bytes()));
    }

    #[test]
    fn a_cut_keeps_whole_characters() {
        let mut t = [Token::QuotedIdent("é".repeat(40))];
        let n = identifiers(&mut t, false);
        assert_eq!(t[0], Token::QuotedIdent("é".repeat(31)));
        assert_eq!(n.len(), 1);
        let mut m = [Token::Ident("a".repeat(70))];
        assert_eq!(identifiers(&mut m, true), Vec::<String>::new());
        assert_eq!(m[0], Token::Ident("a".repeat(70)));
    }
}
