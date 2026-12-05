//! Basic and extended regular expressions rewritten into the advanced syntax
//! the parser reads.
//!
//! Basic is the `b` option, and `e` as a function flag, which PostgreSQL
//! 18.6 also compiles as basic. In a basic expression `\(` `\)` group, `\{m,n\}`
//! bounds, `\<` `\>` mark word starts and ends and `\1`..`\9` refer back;
//! `+ ? | ( ) { }` are ordinary characters, and so is any other escaped
//! character (`\d` is `d`). `*` is ordinary at the start of the expression
//! or of a group, `^` anchors only there and `$` only at the end of either,
//! and a backslash inside brackets is itself.
//!
//! Extended is the embedded `(?e)`. It has `|`, groups and bounds, but a
//! backslash makes the next character ordinary (`\1` is `1`), `(?` starts
//! nothing, and a quantifier needs an atom that is not already quantified.

use alloc::vec::Vec;

use crate::eval::EvalError;

fn invalid(what: &str) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("invalid regular expression: {what}"),
    }
}

/// the advanced spelling of the extended expression `src`
pub(super) fn extended_to_advanced(src: &[char]) -> Result<Vec<char>, EvalError> {
    let mut out = Vec::with_capacity(src.len() + 8);
    // whether the last token can take a quantifier, and whether it is one
    let (mut operand, mut quantified) = (false, false);
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        let next = src.get(i + 1).copied();
        let mut atom = true;
        match c {
            '\\' => {
                let e = next.ok_or_else(|| invalid("invalid escape \\ sequence"))?;
                push_literal(&mut out, e);
                i += 2;
                (operand, quantified) = (true, false);
                continue;
            }
            '[' => {
                i = copy_bracket(src, i, &mut out);
                (operand, quantified) = (true, false);
                continue;
            }
            '(' if next == Some('?') => return Err(invalid("quantifier operand invalid")),
            '(' | '|' | '^' | '$' => {
                out.push(c);
                atom = false;
            }
            '*' | '+' | '?' => {
                if !operand || quantified {
                    return Err(invalid("quantifier operand invalid"));
                }
                out.push(c);
                quantified = true;
                i += 1;
                continue;
            }
            '{' if next.is_some_and(|d| d.is_ascii_digit()) => {
                if !operand || quantified {
                    return Err(invalid("quantifier operand invalid"));
                }
                let close = (i..src.len())
                    .find(|&j| src[j] == '}')
                    .ok_or_else(|| invalid("braces {} not balanced"))?;
                out.extend_from_slice(&src[i..=close]);
                quantified = true;
                i = close + 1;
                continue;
            }
            '{' => push_literal(&mut out, c),
            _ => out.push(c),
        }
        (operand, quantified) = (atom, false);
        i += 1;
    }
    Ok(out)
}

/// the advanced spelling of the basic expression `src`
pub(super) fn basic_to_advanced(src: &[char]) -> Result<Vec<char>, EvalError> {
    let mut out = Vec::with_capacity(src.len() + 8);
    // start of the expression or of a `\(` group, where `*` is literal and
    // `^` anchors
    let mut at_start = true;
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        let next = src.get(i + 1).copied();
        let was_start = at_start;
        at_start = false;
        match c {
            '\\' => {
                let e = next.ok_or_else(|| invalid("invalid escape \\ sequence"))?;
                i += 2;
                match e {
                    '(' => {
                        out.push('(');
                        at_start = true;
                    }
                    ')' => out.push(')'),
                    '<' => out.extend(['\\', 'm']),
                    '>' => out.extend(['\\', 'M']),
                    '1'..='9' => out.extend(['\\', e]),
                    '{' => {
                        let close = (i + 1..src.len())
                            .find(|&j| src[j - 1] == '\\' && src[j] == '}')
                            .ok_or_else(|| invalid("braces {} not balanced"))?;
                        out.push('{');
                        out.extend_from_slice(&src[i..close - 1]);
                        out.push('}');
                        i = close + 1;
                    }
                    _ => push_literal(&mut out, e),
                }
                continue;
            }
            '*' if was_start => push_literal(&mut out, '*'),
            '^' if was_start => {
                out.push('^');
                at_start = true;
            }
            '$' if next.is_none() || (next == Some('\\') && src.get(i + 2) == Some(&')')) => {
                out.push('$')
            }
            '[' => {
                i = copy_bracket(src, i, &mut out);
                continue;
            }
            '.' | '*' => out.push(c),
            _ => push_literal(&mut out, c),
        }
        i += 1;
    }
    Ok(out)
}

/// `c` as an ordinary character of an advanced expression
fn push_literal(out: &mut Vec<char>, c: char) {
    if !c.is_alphanumeric() && !c.is_whitespace() && c != '_' {
        out.push('\\');
    }
    out.push(c);
}

/// Copy the bracket expression opening at `src[at]`, escaping backslashes
/// (ordinary characters here, class escapes in the advanced syntax); returns
/// the index after it. An unclosed one is copied to the end for the parser
/// to reject.
fn copy_bracket(src: &[char], at: usize, out: &mut Vec<char>) -> usize {
    out.push('[');
    let mut i = at + 1;
    if src.get(i) == Some(&'^') {
        out.push('^');
        i += 1;
    }
    let mut first = true;
    while i < src.len() {
        let c = src[i];
        if c == ']' && !first {
            out.push(']');
            return i + 1;
        }
        first = false;
        if c == '[' && matches!(src.get(i + 1), Some(':' | '.' | '=')) {
            let kind = src[i + 1];
            let end = (i + 2..src.len().saturating_sub(1))
                .find(|&j| src[j] == kind && src[j + 1] == ']')
                .map_or(src.len(), |j| j + 2);
            out.extend_from_slice(&src[i..end]);
            i = end;
            continue;
        }
        if c == '\\' {
            out.push('\\');
        }
        out.push(c);
        i += 1;
    }
    i
}
