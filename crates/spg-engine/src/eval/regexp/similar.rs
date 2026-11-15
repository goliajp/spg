//! SQL `SIMILAR TO` patterns rewritten as POSIX regexes.

use alloc::string::String;

use crate::eval::EvalError;

/// v7.39 (read01 regexp.c) — clean-room SQL `SIMILAR TO` → POSIX regex
/// transform (PG's similar_escape_internal contract): wrap `^(?: … )$`,
/// `%` → `.*`, `_` → `.`, `(` → non-capturing `(?:`, regex metachars
/// `\ . ^ $` escaped, bracket classes pass through (nesting tracked),
/// the escape character hides the next char, and the escape-double-quote
/// separators split the pattern into `^(?:p1){1,1}?(p2){1,1}(?:p3)$`
/// for SUBSTRING (part2 is the one capturing group).
pub(crate) fn similar_to_regex(pat: &str, esc: Option<&str>) -> Result<String, EvalError> {
    similar_to_regex_mode(pat, esc, false)
}

/// The `for_substring` mode emits a backtracking-friendly shape for SPG's
/// enumerating matcher: the part separators become plain `)(` / `)(?:`
/// (dropping PG's `{1,1}?` / `{1,1}` wrappers, which pin the inner
/// quantifiers to a single end position) and part1's `%` compiles to the
/// lazy `.*?` so the captured part2 starts at the EARLIEST position — the
/// SQL "smallest part1" rule. The default mode is byte-identical to PG's
/// similar_escape output (exposed via similar_to_escape()).
pub(super) fn similar_to_regex_mode(
    pat: &str,
    esc: Option<&str>,
    for_substring: bool,
) -> Result<String, EvalError> {
    let esc_char: Option<char> = match esc {
        None => Some('\\'),
        Some("") => None,
        Some(e) => {
            let mut it = e.chars();
            let c = it.next();
            if it.next().is_some() {
                return Err(EvalError::TypeMismatch {
                    detail: "invalid escape string".into(),
                });
            }
            c
        }
    };
    let mut out = String::with_capacity(pat.len() * 3 + 8);
    out.push_str("^(?:");
    let mut nquotes = 0u8;
    let mut afterescape = false;
    let mut bracket_depth = 0i32;
    let mut charclass_pos = 0i32;
    for c in pat.chars() {
        if afterescape {
            if c == '"' && bracket_depth < 1 {
                match nquotes {
                    0 => out.push_str(if for_substring { ")(" } else { "){1,1}?(" }),
                    1 => out.push_str(if for_substring { ")(?:" } else { "){1,1}(?:" }),
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: "SQL regular expression may not contain more than \
                                     two escape-double-quote separators"
                                .into(),
                        });
                    }
                }
                nquotes += 1;
            } else {
                out.push('\\');
                out.push(c);
                charclass_pos = 3;
            }
            afterescape = false;
        } else if Some(c) == esc_char {
            afterescape = true;
        } else if bracket_depth > 0 {
            if c == '\\' {
                out.push('\\');
            }
            out.push(c);
            if c == ']' && charclass_pos > 2 {
                bracket_depth -= 1;
            } else if c == '[' {
                bracket_depth += 1;
                charclass_pos = 3;
            } else if c == '^' {
                charclass_pos += 1;
            } else {
                charclass_pos = 3;
            }
        } else if c == '[' {
            out.push('[');
            bracket_depth = 1;
            charclass_pos = 1;
        } else if c == '%' {
            // Substring mode: part1 (before the first escape-double-quote)
            // must match as little as possible.
            out.push_str(if for_substring && nquotes == 0 {
                ".*?"
            } else {
                ".*"
            });
        } else if c == '_' {
            out.push('.');
        } else if c == '(' {
            out.push_str("(?:");
        } else if matches!(c, '\\' | '.' | '^' | '$') {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out.push_str(")$");
    Ok(out)
}
