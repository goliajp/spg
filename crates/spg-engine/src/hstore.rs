//! hstore's text form: read, ordered as hstore keeps its pairs, written.

use alloc::string::ToString;
use alloc::vec::Vec;

/// v7.17.0 Phase 3.P0-39 — parse a PG `hstore` text literal into
/// a flat key→value map. Empty string → empty map. Duplicate
/// keys keep the FIRST occurrence (PG18-measured, round 780; the old
/// note claimed last-write-wins).
///
/// Accepted shapes (minimal subset):
///   * `'a=>1, b=>2'`            — bareword keys/values
///   * `'"a"=>"1", "b"=>"2"'`    — quoted keys/values
///   * `'a=>NULL'`               — case-insensitive NULL token
///     surfaces as `None` (no quotes around NULL)
///
/// Returns None on parse failure → caller surfaces as hard error.
pub(crate) fn parse_hstore_str(
    s: &str,
) -> Option<Vec<(alloc::string::String, Option<alloc::string::String>)>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut out: Vec<(alloc::string::String, Option<alloc::string::String>)> = Vec::new();
    let skip_ws = |bytes: &[u8], i: &mut usize| {
        while *i < bytes.len() && matches!(bytes[*i], b' ' | b'\t' | b'\n' | b'\r') {
            *i += 1;
        }
    };
    let parse_token = |bytes: &[u8], i: &mut usize| -> Option<alloc::string::String> {
        if *i >= bytes.len() {
            return None;
        }
        if bytes[*i] == b'"' {
            *i += 1;
            // bytes, decoded once whole: a character may take several
            let mut out = Vec::new();
            while *i < bytes.len() {
                match bytes[*i] {
                    b'"' => {
                        *i += 1;
                        return alloc::string::String::from_utf8(out).ok();
                    }
                    b'\\' if *i + 1 < bytes.len() => {
                        out.push(bytes[*i + 1]);
                        *i += 2;
                    }
                    c => {
                        out.push(c);
                        *i += 1;
                    }
                }
            }
            None
        } else {
            let start = *i;
            while *i < bytes.len()
                && !matches!(bytes[*i], b' ' | b'\t' | b'\n' | b'\r' | b',' | b'=')
            {
                *i += 1;
            }
            if *i == start {
                return None;
            }
            Some(alloc::str::from_utf8(&bytes[start..*i]).ok()?.to_string())
        }
    };
    skip_ws(bytes, &mut i);
    while i < bytes.len() {
        let key = parse_token(bytes, &mut i)?;
        skip_ws(bytes, &mut i);
        if i + 1 >= bytes.len() || bytes[i] != b'=' || bytes[i + 1] != b'>' {
            return None;
        }
        i += 2;
        skip_ws(bytes, &mut i);
        // Check for unquoted NULL token (case-insensitive).
        let val_token = if i + 4 <= bytes.len()
            && bytes[i..i + 4].eq_ignore_ascii_case(b"NULL")
            && (i + 4 == bytes.len() || matches!(bytes[i + 4], b' ' | b'\t' | b',' | b'\n' | b'\r'))
        {
            i += 4;
            None
        } else {
            Some(parse_token(bytes, &mut i)?)
        };
        // v7.39 (round 780, F31-D1) — PG's hstore_in keeps the FIRST
        // occurrence of a duplicate key (measured: 'a=>1, a=>2' is
        // "a"=>"1"); the old arm replaced it and the comment claimed
        // last-write-wins matched PG.
        if out.iter().any(|(k, _)| k == &key) {
            // keep the first
        } else {
            out.push((key, val_token));
        }
        skip_ws(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            skip_ws(bytes, &mut i);
            continue;
        }
        return None;
    }
    Some(out)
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
