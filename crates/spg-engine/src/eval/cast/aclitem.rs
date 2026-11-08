//! aclitem's text form, `grantee=privileges/grantor`, read as PostgreSQL's
//! input function reads it and printed in its canonical form: privileges in
//! a fixed order, each with `*` when it carries the grant option.

use alloc::string::String;

use crate::eval::EvalError;

/// The privilege letters, in the order they are printed.
const MODES: &str = "arwdDxtXUCTcsAm";

fn refused(detail: String) -> EvalError {
    EvalError::TypeMismatch { detail }
}

/// A role name at the start of `s`: double-quoted (`""` for a quote) or
/// bare letters, digits and `_`, case kept as written.
fn name(s: &mut &str) -> String {
    let mut out = String::new();
    if let Some(rest) = s.strip_prefix('"') {
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '"' {
                if matches!(chars.peek(), Some((_, '"'))) {
                    chars.next();
                    out.push('"');
                    continue;
                }
                *s = &rest[i + 1..];
                return out;
            }
            out.push(c);
        }
        *s = "";
        return out;
    }
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    out.push_str(&s[..end]);
    *s = &s[end..];
    out
}

/// A name printed bare when it is letters, digits and `_` only.
fn put_name(out: &mut String, n: &str) {
    if n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        out.push_str(n);
    } else {
        out.push('"');
        out.push_str(&n.replace('"', "\"\""));
        out.push('"');
    }
}

/// The canonical text of the aclitem `text`, or the error PostgreSQL gives.
/// A missing grantor, which PostgreSQL fills with the bootstrap superuser,
/// is refused here, and role names are not looked up.
pub(crate) fn canonical(text: &str) -> Result<String, EvalError> {
    let mut s = text.trim_start();
    let mut grantee = name(&mut s);
    s = s.trim_start();
    if !s.starts_with('=') {
        if !(grantee.eq_ignore_ascii_case("group") || grantee.eq_ignore_ascii_case("user")) {
            return Err(refused(alloc::format!(
                "unrecognized key word: \"{grantee}\"\nHINT:  ACL key word must be \"group\" or \"user\"."
            )));
        }
        s = s.trim_start();
        grantee = name(&mut s);
        s = s.trim_start();
    }
    let Some(rest) = s.strip_prefix('=') else {
        return Err(refused(String::from("missing \"=\" sign")));
    };
    s = rest;
    // (granted, with grant option) per letter of MODES
    let mut held = [(false, false); MODES.len()];
    let mut last: Option<usize> = None;
    while let Some(c) = s
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic() || *c == '*')
    {
        s = &s[1..];
        if c == '*' {
            if let Some(i) = last {
                held[i].1 = true;
            }
            continue;
        }
        let i = MODES.find(c).ok_or_else(|| {
            refused(alloc::format!(
                "invalid mode character: must be one of \"{MODES}\""
            ))
        })?;
        held[i].0 = true;
        last = Some(i);
    }
    let Some(rest) = s.strip_prefix('/') else {
        return Err(refused(String::from("a name must follow the \"/\" sign")));
    };
    s = rest;
    let grantor = name(&mut s);
    if grantor.is_empty() {
        return Err(refused(String::from("a name must follow the \"/\" sign")));
    }
    if !s.trim().is_empty() {
        return Err(refused(String::from(
            "extra garbage at the end of the ACL specification",
        )));
    }
    let mut out = String::new();
    put_name(&mut out, &grantee);
    out.push('=');
    for (c, (granted, option)) in MODES.chars().zip(held) {
        if granted {
            out.push(c);
            if option {
                out.push('*');
            }
        }
    }
    out.push('/');
    put_name(&mut out, &grantor);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::canonical;
    use crate::eval::EvalError;

    /// Each answer is PostgreSQL 18.6's for the same text.
    #[test]
    fn an_aclitem_reads_and_prints_as_postgresql_does() {
        for (text, want) in [
            ("bench=r/bench", "bench=r/bench"),
            ("=r/bench", "=r/bench"),
            ("bench=r*/bench", "bench=r*/bench"),
            ("bench=rr/bench", "bench=r/bench"),
            ("bench=wr/bench", "bench=rw/bench"),
            ("bench=Uarw*/bench", "bench=arw*U/bench"),
            ("bench=*r/bench", "bench=r/bench"),
            ("bench=rw*r/bench", "bench=rw*/bench"),
            ("bench=mA/bench", "bench=Am/bench"),
            ("=/bench", "=/bench"),
            ("group r53=r/bench", "r53=r/bench"),
            ("user bench=r/bench", "bench=r/bench"),
            (" bench=r/bench ", "bench=r/bench"),
            ("\"bench\"=r/\"bench\"", "bench=r/bench"),
        ] {
            assert_eq!(canonical(text).unwrap(), want, "{text}");
        }
        for (text, want) in [
            (
                "bench=q/bench",
                "invalid mode character: must be one of \"arwdDxtXUCTcsAm\"",
            ),
            (
                "bench=r/bench/x",
                "extra garbage at the end of the ACL specification",
            ),
            (
                "bench=r/bench,",
                "extra garbage at the end of the ACL specification",
            ),
            ("x", "unrecognized key word: \"x\""),
            ("", "unrecognized key word: \"\""),
            ("bench=r/", "a name must follow the \"/\" sign"),
        ] {
            let EvalError::TypeMismatch { detail: got } = canonical(text).unwrap_err() else {
                panic!("{text}");
            };
            assert!(got.contains(want), "{text}: {got}");
        }
    }
}
