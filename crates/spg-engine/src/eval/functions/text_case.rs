//! Case mapping one character at a time, as PostgreSQL 18.6 does under a
//! libc collation: a character whose case form is several characters keeps
//! itself in upper case (`upper('straße')` is `STRAßE`), and takes the first
//! in lower case (`lower('İ')` is `i`); Greek's final sigma is not applied.

pub(crate) fn upper_char(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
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
