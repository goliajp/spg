//! Case mapping one character at a time, as PostgreSQL 18.6 does under a
//! libc collation: a character whose case form is several characters keeps
//! itself in upper case (`upper('straße')` is `STRAßE`), and takes the first
//! in lower case (`lower('İ')` is `i`); Greek's final sigma is not applied.

pub(crate) fn upper_char(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => simple_upper(c),
    }
}

/// The one-character uppercase of a character whose full uppercase is
/// several: itself, except for the Greek small letters with a subscript
/// iota, whose capital keeps the iota subscript (`ᾳ` is `ᾼ`, not `ΑΙ`).
fn simple_upper(c: char) -> char {
    match c {
        '\u{1F80}'..='\u{1F87}' | '\u{1F90}'..='\u{1F97}' | '\u{1FA0}'..='\u{1FA7}' => {
            char::from_u32(c as u32 + 8).unwrap_or(c)
        }
        '\u{1FB3}' => '\u{1FBC}',
        '\u{1FC3}' => '\u{1FCC}',
        '\u{1FF3}' => '\u{1FFC}',
        _ => c,
    }
}

pub(crate) fn lower_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

pub(crate) fn upper(s: &str) -> alloc::string::String {
    s.chars().map(upper_char).collect()
}

pub(crate) fn lower(s: &str) -> alloc::string::String {
    s.chars().map(lower_char).collect()
}
