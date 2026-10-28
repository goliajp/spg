//! A relation name given as text, as `regclass` input reads one: names
//! separated by dots, each either double-quoted (a doubled quote standing
//! for one) or a run of characters up to a space or a dot, with spaces
//! allowed around the dots and nothing else between them.

use alloc::borrow::Cow;
use alloc::string::String;

use super::EvalError;

/// The catalog key `text` names and whether it names a schema, or `text`
/// refused as PostgreSQL refuses it: no name, or anything but a dot
/// between two (42602), or more than three parts (42601). Of three, the
/// first is the database.
pub(crate) fn key(text: &str) -> Result<(String, bool), EvalError> {
    let mut parts = parts(text, "relation")?;
    let n = parts.len();
    Ok(if n == 1 {
        (parts.swap_remove(0), false)
    } else {
        let key = spg_sql::namespace::qualified_key(&parts[n - 2], &parts[n - 1]);
        (key, true)
    })
}

/// [`key`] keeping a written `public.`, for a lookup that must not go
/// along the search path, as `regproc` input reads a function's name.
pub(crate) fn written_key(text: &str) -> Result<String, EvalError> {
    use spg_sql::namespace as ns;
    Ok(match parts(text, "qualified")?.as_slice() {
        [.., schema, name] if schema == ns::PUBLIC => ns::written_key(name),
        [.., schema, name] => ns::qualified_key(schema, name),
        [name] => name.clone(),
        [] => unreachable!("a name has at least one part"),
    })
}

/// The message `text` is refused with as a name, `what` naming the kind
/// for the too-many-parts case; `None` when it reads as one.
#[must_use]
pub fn refusal(text: &str, what: &str) -> Option<String> {
    match parts(text, what) {
        Err(EvalError::Raised { message, .. }) => Some(message),
        _ => None,
    }
}

/// The names `text` is made of, refused as [`key`] says; too many is an
/// improper `what` name.
fn parts(text: &str, what: &str) -> Result<alloc::vec::Vec<String>, EvalError> {
    let invalid = || EvalError::Raised {
        sqlstate: Cow::Borrowed("42602"),
        message: String::from("invalid name syntax"),
    };
    let mut parts: alloc::vec::Vec<String> = alloc::vec::Vec::new();
    let mut rest = text.trim_start();
    loop {
        let (part, after) = if let Some(quoted) = rest.strip_prefix('"') {
            let mut part = String::new();
            let mut chars = quoted.char_indices();
            loop {
                match chars.next() {
                    Some((i, '"')) if quoted[i + 1..].starts_with('"') => {
                        part.push('"');
                        chars.next();
                    }
                    Some((i, '"')) => break (part, &quoted[i + 1..]),
                    Some((_, c)) => part.push(c),
                    None => return Err(invalid()),
                }
            }
        } else {
            let end = rest
                .find(|c: char| c == '.' || c.is_whitespace())
                .unwrap_or(rest.len());
            if end == 0 {
                return Err(invalid());
            }
            (rest[..end].to_ascii_lowercase(), &rest[end..])
        };
        parts.push(part);
        rest = after.trim_start();
        match rest.strip_prefix('.') {
            Some(next) => rest = next.trim_start(),
            None if rest.is_empty() => break,
            None => return Err(invalid()),
        }
    }
    let n = parts.len();
    if n > 3 {
        return Err(EvalError::Raised {
            sqlstate: Cow::Borrowed("42601"),
            message: alloc::format!(
                "improper {what} name (too many dotted names): {}",
                parts.join(".")
            ),
        });
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(text: &str) -> Option<String> {
        match key(text) {
            Ok(_) => None,
            Err(EvalError::Raised { sqlstate, .. }) => Some(String::from(sqlstate)),
            Err(other) => panic!("{other:?}"),
        }
    }

    #[test]
    fn names_are_read_as_regclass_input_reads_them() {
        for ok in [
            "hv",
            "public.hv",
            "\"hv\"",
            " hv ",
            "a . b",
            "\"a\"\"b\".c",
            "db.s.t",
        ] {
            assert_eq!(code(ok), None, "{ok}");
        }
        for bad in [
            "",
            "  ",
            "select a from hn",
            "a.",
            ".a",
            "a..b",
            "\"a",
            "a b",
        ] {
            assert_eq!(code(bad).as_deref(), Some("42602"), "{bad}");
        }
        assert_eq!(code("a.b.c.d").as_deref(), Some("42601"));
        let q = |s: &str, t: &str| (spg_sql::namespace::qualified_key(s, t), true);
        assert_eq!(key(" HV ").unwrap(), (String::from("hv"), false));
        assert_eq!(key("public . hv").unwrap(), q("public", "hv"));
        assert_eq!(key("\"a\"\"b\".c").unwrap(), q("a\"b", "c"));
        assert_eq!(key("db.s.t").unwrap(), q("s", "t"));
    }
}
