//! Case-insensitive matching as PostgreSQL 18.6 does it in a UTF8 database
//! under a libc locale: each character the pattern names also matches its
//! upper- and lower-case forms, one character for one. The pattern side
//! decides, so a pattern `ς` matches `Σ` but a pattern `Σ` does not match
//! `ς`, and `ß`, whose upper case is two letters, adds nothing.

use alloc::vec::Vec;

use super::{ClassMember, ReNode};
use crate::eval::functions::text_case::{lower_char, upper_char};

/// Rewrite a compiled regex so every literal and class member also matches
/// its other case forms — the engine has no case-insensitive match mode, so
/// `~*`, the `i` flag and `(?i)` fold the tree instead.
pub(super) fn fold_case(node: &mut ReNode) {
    match node {
        ReNode::Literal(c) => {
            let mut members = Vec::new();
            push_forms(*c, &mut members);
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
                    ClassMember::Single(c) => push_forms(c, &mut extra),
                    ClassMember::Range(a, b) => push_range_forms(a, b, &mut extra),
                    ClassMember::NotInSet(_) => {}
                }
            }
            members.extend(extra);
        }
        ReNode::Quant { inner, .. }
        | ReNode::Lookahead { inner, .. }
        | ReNode::Group { inner, .. } => fold_case(inner),
        ReNode::Concat(items) | ReNode::Alt(items) => items.iter_mut().for_each(fold_case),
        // the captured text and the text at the backreference are compared
        // by their lower-case forms at match time
        ReNode::Backref { ci, .. } => *ci = true,
        _ => {}
    }
}

fn push_forms(c: char, out: &mut Vec<ClassMember>) {
    let (up, low) = (upper_char(c), lower_char(c));
    if up != c {
        out.push(ClassMember::Single(up));
    }
    if low != c && low != up {
        out.push(ClassMember::Single(low));
    }
}

/// The case forms of a range's characters that fall outside the range,
/// merged into runs: `[а-я]` adds `А-Я` as one range.
fn push_range_forms(a: char, b: char, out: &mut Vec<ClassMember>) {
    let mut forms: Vec<char> = (a..=b)
        .flat_map(|c| [upper_char(c), lower_char(c)])
        .filter(|f| !(a..=b).contains(f))
        .collect();
    forms.sort_unstable();
    forms.dedup();
    let mut i = 0;
    while i < forms.len() {
        let (first, mut last) = (forms[i], forms[i]);
        while forms
            .get(i + 1)
            .is_some_and(|&n| n as u32 == last as u32 + 1)
        {
            i += 1;
            last = forms[i];
        }
        out.push(if first == last {
            ClassMember::Single(first)
        } else {
            ClassMember::Range(first, last)
        });
        i += 1;
    }
}
