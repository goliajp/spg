//! The default text search parser's walk over a document: which runs
//! are tokens, and the blanks between them.

use alloc::string::String;
use alloc::vec::Vec;

use super::classify::classify_into;
use super::{Token, TokenType};

/// v7.39 (round 651) — split `text` the way PG's default parser does.
///
/// What this replaces was sixteen lines: "split on anything that is not
/// alphanumeric". Measured against PG across its 23 token types, that
/// agreed on FOUR — asciiword, word, numword and uint — and differed on
/// thirteen. `user@example.com` indexed as `user`, `example`, `com` so a
/// search for the address found nothing; `3.14` became `3` and `14`;
/// `-42` lost its sign; and `<b>x</b>` put the tag name `b` INTO the
/// index, twice. That last one is not a near-miss, it is markup
/// polluting the search results.
///
/// Recognised here, longest-shape-first because the shapes nest (an
/// email contains a host, a url contains a host and a path):
/// tag, entity, url/protocol, email, file, host, version, sfloat,
/// float, signed int, hyphenated word (compound AND parts, as PG emits
/// both), and finally plain words and unsigned integers.
pub fn tokenize_typed(text: &str) -> Vec<Token> {
    let b: Vec<char> = text.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0usize;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    // what no token takes is a `blank` token, one for each run of it
    let mut blank: Option<usize> = None;
    let flush = |out: &mut Vec<Token>, blank: &mut Option<usize>, to: usize| {
        if let Some(from) = blank.take() {
            out.push(Token {
                text: b[from..to].iter().collect(),
                ty: TokenType::Blank,
            });
        }
    };
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            blank.get_or_insert(i);
            i += 1;
            continue;
        }
        // `<...>` — an XML tag. PG emits it as a `tag` token, which no
        // configuration maps, so nothing of it reaches the index.
        if c == '<'
            && let Some(end) = (i + 1..b.len()).find(|&j| b[j] == '>')
        {
            flush(&mut out, &mut blank, i);
            out.push(Token {
                text: b[i..=end].iter().collect(),
                ty: TokenType::Tag,
            });
            i = end + 1;
            continue;
        }
        // `&name;` / `&#123;` — an XML entity, likewise unmapped.
        if c == '&'
            && let Some(end) = (i + 1..b.len().min(i + 12)).find(|&j| b[j] == ';')
            && end > i + 1
        {
            flush(&mut out, &mut blank, i);
            out.push(Token {
                text: b[i..=end].iter().collect(),
                ty: TokenType::Entity,
            });
            i = end + 1;
            continue;
        }
        // A leading `/` belongs to the path it starts: PG's `file` token for `/usr/local/bin` keeps
        // it, and a token that drops it is a different string to search for.
        let leading_slash = c == '/' && i + 1 < b.len() && is_word(b[i + 1]);
        if is_word(c) || leading_slash || (c == '-' && i + 1 < b.len() && b[i + 1].is_ascii_digit())
        {
            let start = i;
            // A signed integer only counts as one at the start of a run.
            let signed = c == '-';
            if signed || leading_slash {
                i += 1;
            }
            while i < b.len() && (is_word(b[i]) || matches!(b[i], '.' | '@' | '/' | '-' | ':')) {
                // Stop before a trailing separator that is really punctuation: `end.` / `a/b,` —
                // the separator has to be followed by more of the token.
                if matches!(b[i], '.' | '@' | '/' | '-' | ':')
                    && (i + 1 >= b.len() || !(is_word(b[i + 1]) || b[i + 1] == '/'))
                {
                    break;
                }
                i += 1;
            }
            // `_` joins only a host, a file or a url; a word stops at it
            let joined = b[start..i]
                .iter()
                .any(|c| matches!(c, '.' | '@' | '/' | ':'));
            if !joined && let Some(u) = (start..i).find(|&j| b[j] == '_') {
                if u == start {
                    blank.get_or_insert(start);
                    i = start + 1;
                    continue;
                }
                i = u;
            }
            flush(&mut out, &mut blank, start);
            let raw: String = b[start..i].iter().collect();
            classify_into(&raw, signed, &mut out);
            continue;
        }
        blank.get_or_insert(i);
        i += 1;
    }
    flush(&mut out, &mut blank, b.len());
    out
}
