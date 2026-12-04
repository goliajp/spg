//! hstore's text form: read, ordered as hstore keeps its pairs, written.

use alloc::vec::Vec;

/// An hstore's text read into its pairs, the first of a repeated key kept,
/// in hstore's order; the error in hstore's words, its position a byte
/// offset.
///
/// A key or value is quoted (a backslash escapes the next character) or
/// bare: it starts at any character but white space, and a backslash
/// escapes there too; a bare key ends at white space or `=`, a bare value
/// at white space or `,`, and a bare value spelled `NULL` in any case is
/// NULL. `=>` follows a key directly; a pair is followed by `,` or the end,
/// and a trailing `,` is allowed.
pub(crate) fn parse_hstore_str(s: &str) -> Result<Vec<Pair>, alloc::string::String> {
    let b = s.as_bytes();
    let end = || alloc::string::String::from("syntax error in hstore: unexpected end of string");
    let near = |i: usize| {
        let c = s[i..].chars().next().unwrap_or(' ');
        alloc::format!("syntax error in hstore, near \"{c}\" at position {i}")
    };
    let skip = |i: &mut usize| {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    // a token and whether it was quoted
    let token =
        |i: &mut usize, stop: u8| -> Result<(alloc::string::String, bool), alloc::string::String> {
            let quoted = b.get(*i) == Some(&b'"');
            if quoted {
                *i += 1;
            }
            let start = *i;
            let mut out = Vec::new();
            loop {
                let Some(&c) = b.get(*i) else {
                    return if quoted { Err(end()) } else { break };
                };
                match c {
                    b'"' if quoted => {
                        *i += 1;
                        break;
                    }
                    b'\\' => {
                        out.push(*b.get(*i + 1).ok_or_else(end)?);
                        *i += 2;
                    }
                    c if !quoted && (c.is_ascii_whitespace() || (c == stop && *i > start)) => break,
                    c if !quoted && c == stop && stop == b'=' => break,
                    c => {
                        out.push(c);
                        *i += 1;
                    }
                }
            }
            let text = alloc::string::String::from_utf8(out).map_err(|_| end())?;
            Ok((text, quoted))
        };
    let mut out: Vec<Pair> = Vec::new();
    let mut i = 0;
    loop {
        skip(&mut i);
        if i >= b.len() {
            break;
        }
        let at = i;
        let (key, quoted) = token(&mut i, b'=')?;
        if key.is_empty() && !quoted {
            return Err(near(at));
        }
        skip(&mut i);
        match (b.get(i), b.get(i + 1)) {
            (Some(b'='), Some(b'>')) => i += 2,
            (None, _) | (Some(b'='), None) => return Err(end()),
            (Some(b'='), Some(_)) => return Err(near(i + 1)),
            (Some(_), _) => return Err(near(i)),
        }
        skip(&mut i);
        if i >= b.len() {
            return Err(end());
        }
        let (value, quoted) = token(&mut i, b',')?;
        let value = (quoted || !value.eq_ignore_ascii_case("null")).then_some(value);
        if !out.iter().any(|(k, _)| *k == key) {
            out.push((key, value));
        }
        skip(&mut i);
        match b.get(i) {
            None => break,
            Some(b',') => i += 1,
            Some(_) => return Err(near(i)),
        }
    }
    hstore_order(&mut out);
    Ok(out)
}

/// Why `text` is no hstore, in hstore's words; `None` when it is one.
#[must_use]
pub fn hstore_input_error(text: &str) -> Option<alloc::string::String> {
    parse_hstore_str(text).err()
}

/// hstore's own order of its pairs, which its text and every comparison
/// follow: shorter keys first, then by bytes.
pub(crate) fn hstore_order(pairs: &mut [(alloc::string::String, Option<alloc::string::String>)]) {
    pairs.sort_by(|(a, _), (b, _)| {
        a.len()
            .cmp(&b.len())
            .then_with(|| a.as_bytes().cmp(b.as_bytes()))
    });
}

/// v7.17.0 Phase 3.P0-39 — render a hstore as canonical PG text
/// form `"k"=>"v"` (keys and non-NULL values always quoted;
/// NULL token is bare).
pub(crate) fn format_hstore_str(
    pairs: &[(alloc::string::String, Option<alloc::string::String>)],
) -> alloc::string::String {
    let mut sorted = pairs.to_vec();
    hstore_order(&mut sorted);
    let quoted = |out: &mut alloc::string::String, t: &str| {
        out.push('"');
        for c in t.chars() {
            if matches!(c, '"' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
    };
    let mut out = alloc::string::String::new();
    for (i, (k, v)) in sorted.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        quoted(&mut out, k);
        out.push_str("=>");
        match v {
            None => out.push_str("NULL"),
            Some(val) => quoted(&mut out, val),
        }
    }
    out
}

/// v7.17.0 Phase 3.P0-39 — pub re-export so pgwire + sqllogictest
/// share the single hstore renderer.
pub fn format_hstore_text(
    pairs: &[(alloc::string::String, Option<alloc::string::String>)],
) -> alloc::string::String {
    format_hstore_str(pairs)
}

/// The order hstore's btree sorts by: the keys and values in hstore's
/// order, run together, compared as bytes; then the run's length, the
/// number of pairs, and pair by pair the key's and value's lengths, a NULL
/// value after an empty one.
pub(crate) fn cmp(a: &[Pair], b: &[Pair]) -> core::cmp::Ordering {
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    hstore_order(&mut a);
    hstore_order(&mut b);
    let run = |p: &[Pair]| -> Vec<u8> {
        p.iter()
            .flat_map(|(k, v)| k.bytes().chain(v.iter().flat_map(|v| v.bytes())))
            .collect()
    };
    let (ra, rb) = (run(&a), run(&b));
    let n = ra.len().min(rb.len());
    let pairs = |p: &[Pair]| -> Vec<(usize, usize, bool)> {
        p.iter()
            .map(|(k, v)| {
                (
                    k.len(),
                    v.as_ref().map_or(0, alloc::string::String::len),
                    v.is_none(),
                )
            })
            .collect()
    };
    ra[..n]
        .cmp(&rb[..n])
        .then(ra.len().cmp(&rb.len()))
        .then(a.len().cmp(&b.len()))
        .then_with(|| pairs(&a).cmp(&pairs(&b)))
}

/// The sort key of [`cmp`]'s order.
pub(crate) fn order_key(pairs: &[Pair]) -> crate::orderby::OrderKey {
    use crate::orderby::OrderKey as K;
    let mut p = pairs.to_vec();
    hstore_order(&mut p);
    let mut run = Vec::new();
    for (k, v) in &p {
        run.extend_from_slice(k.as_bytes());
        run.extend_from_slice(v.as_deref().unwrap_or_default().as_bytes());
    }
    let len = |n: usize| K::Int(i128::try_from(n).unwrap_or(i128::MAX));
    let mut parts = alloc::vec![len(run.len()), len(p.len())];
    for (k, v) in &p {
        parts.push(len(k.len()));
        parts.push(len(v.as_ref().map_or(0, alloc::string::String::len)));
        parts.push(K::Int(i128::from(v.is_none())));
    }
    parts.insert(0, K::Bytes(run.into()));
    K::Array(parts)
}

type Pair = (alloc::string::String, Option<alloc::string::String>);

#[cfg(test)]
mod tests {
    use alloc::string::String;

    /// Pairs stored before they were kept in order print in hstore's order.
    #[test]
    fn pairs_print_in_hstores_order() {
        let pairs = [
            (String::from("ccc"), Some(String::from("x"))),
            (String::from("b"), None),
            (String::from("a"), Some(String::from("1"))),
        ];
        assert_eq!(
            super::format_hstore_str(&pairs),
            r#""a"=>"1", "b"=>NULL, "ccc"=>"x""#
        );
    }
}
