//! PG's DETAIL for text that will not become an array.

/// PG's message for a literal that will not become an array, DETAIL and all:
///
/// | literal | DETAIL |
/// |---|---|
/// | `abc` | `Array value must start with "{" or dimension information.` |
/// | `{1,2` | `Unexpected end of input.` |
/// | `{1,2}}` · `{1,2}x` | `Junk after closing right brace.` |
/// | `{1,}` | `Unexpected "}" character.` |
///
/// An element that fails to convert reports its own type's input error.
#[must_use]
pub(crate) fn malformed_array_literal(text: &str) -> alloc::string::String {
    malformed_array_literal_with(text, b',')
}

/// The same for an array whose elements are apart by `delim`.
pub(crate) fn malformed_array_literal_with(text: &str, delim: u8) -> alloc::string::String {
    let t = text.trim();
    let detail = if !t.starts_with('{') {
        "Array value must start with \"{\" or dimension information."
    } else {
        // The array ends at the FIRST unquoted `}` — the same rule the decoder applies, so `{1,2}}`
        // is junk after the brace rather than an unterminated literal.
        match crate::conversions::first_unquoted_close_brace(&t[1..]) {
            None => "Unexpected end of input.",
            Some(close) => {
                let inner = &t[1..1 + close];
                if !t[1 + close + 1..].trim().is_empty() {
                    "Junk after closing right brace."
                } else if inner.trim_end().ends_with(char::from(delim)) {
                    "Unexpected \"}\" character."
                } else if incorrectly_quoted(inner, delim) {
                    "Incorrectly quoted array element."
                } else {
                    "Unexpected end of input."
                }
            }
        }
    };
    alloc::format!("malformed array literal: \"{text}\" DETAIL: {detail}")
}

/// Whether an element of `inner` has a quote out of place: something
/// other than a delimiter after a quoted element, or a quote inside an
/// unquoted one.
fn incorrectly_quoted(inner: &str, delim: u8) -> bool {
    let bs = inner.as_bytes();
    let mut i = 0;
    while i < bs.len() {
        while i < bs.len() && bs[i].is_ascii_whitespace() {
            i += 1;
        }
        if bs.get(i) == Some(&b'"') {
            i += 1;
            while i < bs.len() && bs[i] != b'"' {
                i += if bs[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            while i < bs.len() && bs[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bs.len() && bs[i] != delim {
                return true;
            }
        } else {
            while i < bs.len() && bs[i] != delim {
                match bs[i] {
                    b'"' => return true,
                    b'\\' => i += 2,
                    _ => i += 1,
                }
            }
        }
        i += 1;
    }
    false
}
