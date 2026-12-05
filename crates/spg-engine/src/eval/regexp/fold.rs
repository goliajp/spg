//! Case-insensitive matching as PostgreSQL 18.6 does it in a UTF8 database
//! under a libc locale: each character the pattern names also matches its
//! upper- and lower-case forms, one character for one. The pattern side
//! decides, so a pattern `ς` matches `Σ` but a pattern `Σ` does not match
//! `ς`, and `ß`, whose upper case is two letters, adds nothing. Under `C`,
//! `POSIX` and `ucs_basic` only ASCII letters have other forms.

use alloc::vec::Vec;

use super::{ClassMember, CompiledRe, ReNode};
use crate::eval::EvalError;
use crate::eval::functions::text_case::{lower_char, upper_char};

/// A character's upper- and lower-case forms.
type Forms = fn(char) -> (char, char);

fn unicode_forms(c: char) -> (char, char) {
    (upper_char(c), lower_char(c))
}

fn ascii_forms(c: char) -> (char, char) {
    (c.to_ascii_uppercase(), c.to_ascii_lowercase())
}

/// Rewrite a compiled regex so every literal and class member also matches
/// its other case forms — the engine has no case-insensitive match mode, so
/// `~*`, the `i` flag and `(?i)` fold the tree instead.
pub(super) fn fold_case(node: &mut ReNode) {
    fold_with(node, unicode_forms);
}

/// `pat` compiled to match regardless of the case of its ASCII letters
/// alone, as `~*` does under a collation whose case mapping is ASCII's.
pub(crate) fn compile_ascii_ci(pat: &str) -> Result<CompiledRe, EvalError> {
    let mut re = super::compile_re(pat, false)?;
    fold_with(&mut re.node, ascii_forms);
    Ok(re)
}

fn fold_with(node: &mut ReNode, forms: Forms) {
    match node {
        ReNode::Literal(c) => {
            let mut members = Vec::new();
            push_forms(*c, forms, &mut members);
            if !members.is_empty() {
                members.push(ClassMember::Single(*c));
                *node = ReNode::Class {
                    members,
                    negated: false,
                };
            }
        }
        ReNode::Class { members, .. } => {
            let mut extra: Vec<ClassMember> = Vec::new();
            for m in members.iter() {
                match *m {
                    ClassMember::Single(c) => push_forms(c, forms, &mut extra),
                    ClassMember::Range(a, b) => push_range_forms(a, b, forms, &mut extra),
                    ClassMember::NotInSet(_) => {}
                }
            }
            members.extend(extra);
        }
        ReNode::Quant { inner, .. }
        | ReNode::Lookahead { inner, .. }
        | ReNode::Group { inner, .. } => fold_with(inner, forms),
        ReNode::Concat(items) | ReNode::Alt(items) => {
            items.iter_mut().for_each(|n| fold_with(n, forms));
        }
        // the captured text and the text at the backreference are compared
        // by their lower-case forms at match time
        ReNode::Backref { ci, .. } => *ci = true,
        _ => {}
    }
}

fn push_forms(c: char, forms: Forms, out: &mut Vec<ClassMember>) {
    let (up, low) = forms(c);
    if up != c {
        out.push(ClassMember::Single(up));
    }
    if low != c && low != up {
        out.push(ClassMember::Single(low));
    }
}

/// The case forms of a range's characters that fall outside the range,
/// merged into runs: `[а-я]` adds `А-Я` as one range.
fn push_range_forms(a: char, b: char, forms: Forms, out: &mut Vec<ClassMember>) {
    let mut found: Vec<char> = (a..=b)
        .flat_map(|c| {
            let (up, low) = forms(c);
            [up, low]
        })
        .filter(|f| !(a..=b).contains(f))
        .collect();
    found.sort_unstable();
    found.dedup();
    let mut i = 0;
    while i < found.len() {
        let (first, mut last) = (found[i], found[i]);
        while found
            .get(i + 1)
            .is_some_and(|&n| n as u32 == last as u32 + 1)
        {
            i += 1;
            last = found[i];
        }
        out.push(if first == last {
            ClassMember::Single(first)
        } else {
            ClassMember::Range(first, last)
        });
        i += 1;
    }
}
