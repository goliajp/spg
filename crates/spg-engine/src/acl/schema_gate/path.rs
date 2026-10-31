//! The entries of a `search_path` setting as PostgreSQL reads them: split
//! at commas outside double quotes, a quoted entry kept as written (`""`
//! is one `"`), an unquoted one trimmed and lowercased. `"a, b", public`
//! is two schemas, `a, b` and `public`.

use alloc::string::String;
use alloc::vec::Vec;

pub(crate) fn entries(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = raw.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut name = String::new();
        if chars.next_if_eq(&'"').is_some() {
            while let Some(c) = chars.next() {
                if c == '"' && chars.next_if_eq(&'"').is_none() {
                    break;
                }
                name.push(c);
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ',') {
                name.push(c);
            }
            name = name.trim_end().to_lowercase();
        }
        out.push(name);
        if chars.next().is_none() {
            return out;
        }
    }
}
