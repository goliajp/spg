//! The elements of an array's text, read as PostgreSQL 18.6's `array_in`
//! reads one dimension: elements apart by the delimiter, white space
//! around an unquoted one dropped, a backslash taking the next character as
//! it is, a quoted element ending at its closing quote with nothing but
//! white space after it, and an unquoted `NULL` of any case a NULL.

use alloc::string::String;
use alloc::vec::Vec;

/// Why text is no one-dimensional array, as PostgreSQL's DETAIL says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Malformed {
    Start,
    End,
    Junk,
    Delimiter,
    Close,
    Nested,
    /// a list past the most dimensions an array has
    Deep,
    Open,
    Quoted,
}

impl Malformed {
    pub(crate) fn detail(self, delim: u8) -> String {
        String::from(match self {
            Self::Start => "Array value must start with \"{\" or dimension information.",
            Self::End => "Unexpected end of input.",
            Self::Junk => "Junk after closing right brace.",
            Self::Delimiter => {
                return alloc::format!("Unexpected \"{}\" character.", char::from(delim));
            }
            Self::Close => "Unexpected \"}\" character.",
            Self::Nested => {
                "Multidimensional arrays must have sub-arrays with matching dimensions."
            }
            Self::Deep => crate::array_shape::TOO_DEEP,
            Self::Open => "Unexpected \"{\" character.",
            Self::Quoted => "Incorrectly quoted array element.",
        })
    }
}

/// White space as `array_isspace` has it.
pub(super) fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// The elements of `s` apart by `delim`, or why it is no array.
pub(crate) fn elements(s: &str, delim: u8) -> Result<Vec<Option<String>>, Malformed> {
    match read(s, delim) {
        (items, None) => Ok(items),
        (_, Some(why)) => Err(why),
    }
}

/// The elements read whole before `s` is found to be no array, which
/// PostgreSQL hands to the element type's input first.
pub(crate) fn read_before_error(s: &str, delim: u8) -> Vec<Option<String>> {
    read(s, delim).0
}

fn read(s: &str, delim: u8) -> (Vec<Option<String>>, Option<Malformed>) {
    let mut out = Vec::new();
    let delim = char::from(delim);
    let Some(body) = s.trim_matches(space).strip_prefix('{') else {
        return (out, Some(Malformed::Start));
    };
    let mut chars = body.chars().peekable();
    let ends = |c: char| c == delim || c == '}';
    // `{}`, with nothing but white space between
    while chars.next_if(|&c| space(c)).is_some() {}
    if chars.next_if_eq(&'}').is_some() {
        return (out, chars.any(|c| !space(c)).then_some(Malformed::Junk));
    }
    let refused = loop {
        while chars.next_if(|&c| space(c)).is_some() {}
        match chars.peek().copied() {
            None => break Malformed::End,
            Some('}') => break Malformed::Close,
            Some(c) if c == delim => break Malformed::Delimiter,
            Some('{') => break Malformed::Nested,
            Some('"') => {
                chars.next();
                let mut item = String::new();
                let closed = loop {
                    match chars.next() {
                        None => break false,
                        Some('"') => break true,
                        Some('\\') => match chars.next() {
                            Some(c) => item.push(c),
                            None => break false,
                        },
                        Some(c) => item.push(c),
                    }
                };
                if !closed {
                    break Malformed::End;
                }
                while chars.next_if(|&c| space(c)).is_some() {}
                if chars.peek().is_some_and(|&c| !ends(c)) {
                    break Malformed::Quoted;
                }
                out.push(Some(item));
            }
            Some(_) => {
                // escaped characters are kept, trailing white space is not
                let (mut item, mut kept, mut escaped) = (String::new(), 0, false);
                let mut bad = None;
                while let Some(&c) = chars.peek() {
                    if ends(c) {
                        break;
                    }
                    chars.next();
                    match c {
                        '"' => bad = bad.or(Some(Malformed::Quoted)),
                        '{' => bad = bad.or(Some(Malformed::Open)),
                        '\\' => match chars.next() {
                            Some(e) => {
                                item.push(e);
                                (kept, escaped) = (item.len(), true);
                            }
                            None => bad = bad.or(Some(Malformed::End)),
                        },
                        c => {
                            item.push(c);
                            if !space(c) {
                                kept = item.len();
                            }
                        }
                    }
                }
                if let Some(why) = bad {
                    break why;
                }
                if chars.peek().is_none() {
                    break Malformed::End;
                }
                item.truncate(kept);
                let null = !escaped && item.eq_ignore_ascii_case("NULL");
                out.push((!null).then_some(item));
            }
        }
        match chars.next() {
            None => break Malformed::End,
            Some('}') => {
                return (out, chars.any(|c| !space(c)).then_some(Malformed::Junk));
            }
            Some(_) => {}
        }
    };
    (out, Some(refused))
}
