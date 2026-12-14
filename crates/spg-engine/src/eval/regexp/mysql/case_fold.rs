//! Case-insensitive matching as MySQL's regular expressions do it: two
//! characters match when their Unicode case foldings agree, so `ǅ`
//! matches `ǆ`, `ſ` matches `s`, and `ß`, which folds to `ss`, matches
//! the two letters `ss` in either direction. Unlike PostgreSQL's
//! pattern-side forms (`fold.rs`), the relation is symmetric.
//!
//! A run of pattern letters folding to what one character folds to is
//! matched left to right without overlaps: `sss` takes the first two
//! letters as the run.

use alloc::string::String;
use alloc::vec::Vec;

mod tables;
#[cfg(test)]
mod tests;

use tables::{CASED, FOLDS, ONE_LETTER};

use super::super::{ClassMember, ReNode, variable_length};

/// The folding of `c`: one character, or the letters of a multi-letter
/// folding.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Fold {
    One(char),
    Many(&'static str),
}

fn fold_of(c: char) -> Fold {
    if let Ok(at) = FOLDS.binary_search_by_key(&c, |&(k, _)| k) {
        let folded = FOLDS[at].1;
        let mut chars = folded.chars();
        return match (chars.next(), chars.next()) {
            (Some(one), None) => Fold::One(one),
            _ => Fold::Many(folded),
        };
    }
    Fold::One(single(c.to_lowercase()).unwrap_or(c))
}

fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// The one-character folding a backreference compares by.
fn simple(c: char) -> char {
    match fold_of(c) {
        Fold::One(f) => f,
        Fold::Many(_) => c,
    }
}

/// `c` and the characters its upper and lower cases reach.
fn near(c: char, out: &mut Vec<char>) {
    out.push(c);
    let up = single(c.to_uppercase());
    let low = single(c.to_lowercase());
    out.extend(up);
    out.extend(low);
    out.extend(up.and_then(|u| single(u.to_lowercase())));
    out.extend(low.and_then(|l| single(l.to_uppercase())));
}

/// Every single character whose folding is `fold`; `c` is one of them,
/// or, for a one-letter folding, the folding itself.
fn members(c: char, fold: Fold) -> Vec<char> {
    let mut found = Vec::new();
    near(c, &mut found);
    if let Fold::One(f) = fold {
        near(f, &mut found);
    }
    // of the characters with a folding of their own, those with this one
    // and what their cases reach
    match fold {
        Fold::One(f) => ONE_LETTER
            .iter()
            .filter(|&&(_, to)| to == f)
            .for_each(|&(k, _)| near(k, &mut found)),
        Fold::Many(letters) => FOLDS
            .iter()
            .filter(|&&(_, to)| to == letters)
            .for_each(|&(k, _)| near(k, &mut found)),
    }
    found.retain(|&m| fold_of(m) == fold);
    found.sort_unstable();
    found.dedup();
    found
}

fn class(chars: Vec<char>) -> ReNode {
    ReNode::Class {
        members: chars.into_iter().map(ClassMember::Single).collect(),
        negated: false,
    }
}

/// A literal: the class of its case-equivalents, and for a multi-letter
/// folding also the letters it folds to.
fn literal(c: char) -> ReNode {
    let fold = fold_of(c);
    let same = class(members(c, fold));
    match fold {
        Fold::One(_) => same,
        Fold::Many(letters) => ReNode::Alt(alloc::vec![
            same,
            ReNode::Concat(letters.chars().map(literal).collect()),
        ]),
    }
}

/// The characters with a multi-letter folding that the literals starting
/// `items` spell, with how many literals that takes; the longest first.
fn spelled(items: &[ReNode]) -> Option<(usize, Vec<char>)> {
    let mut letters = String::new();
    let mut runs = Vec::new();
    for item in items.iter().take(3) {
        let ReNode::Literal(c) = item else { break };
        let Fold::One(f) = fold_of(*c) else { break };
        letters.push(f);
        runs.push(letters.clone());
    }
    runs.iter().enumerate().skip(1).rev().find_map(|(at, run)| {
        let chars: Vec<char> = FOLDS
            .iter()
            .filter(|&&(_, f)| f == run.as_str())
            .map(|&(k, _)| k)
            .collect();
        (!chars.is_empty()).then(|| (at + 1, chars))
    })
}

/// Rewrite a compiled regex to match ignoring case as MySQL does.
pub(super) fn fold_case(node: &mut ReNode) {
    match node {
        ReNode::Literal(c) => *node = literal(*c),
        ReNode::Class { members, .. } => {
            let mut extra = Vec::new();
            let mut runs = Vec::new();
            for m in members.iter() {
                match *m {
                    ClassMember::Single(c) => extra.extend(self::members(c, fold_of(c))),
                    ClassMember::Range(a, b) => range_members(a, b, &mut runs),
                    ClassMember::NotInSet(_) => {}
                }
            }
            members.extend(extra.into_iter().map(ClassMember::Single));
            members.extend(runs);
        }
        ReNode::Quant {
            inner, variable, ..
        } => {
            fold_case(inner);
            *variable = variable_length(inner);
        }
        ReNode::Lookahead { inner, .. } | ReNode::Group { inner, .. } => fold_case(inner),
        ReNode::Concat(items) => *items = fold_run(core::mem::take(items)),
        ReNode::Alt(items) => items.iter_mut().for_each(fold_case),
        ReNode::Backref { ci, .. } => *ci = Some(simple),
        _ => {}
    }
}

fn fold_run(items: Vec<ReNode>) -> Vec<ReNode> {
    let mut out = Vec::with_capacity(items.len());
    let mut at = 0;
    while at < items.len() {
        if let Some((taken, chars)) = spelled(&items[at..]) {
            let mut letters = items[at..at + taken].to_vec();
            letters.iter_mut().for_each(fold_case);
            out.push(ReNode::Alt(alloc::vec![
                ReNode::Concat(letters),
                class(chars)
            ]));
            at += taken;
            continue;
        }
        let mut item = items[at].clone();
        fold_case(&mut item);
        out.push(item);
        at += 1;
    }
    out
}

/// The case-equivalents of a range's characters that fall outside it,
/// one-letter foldings only, merged into runs: `[a-z]` adds `A-Z`, `K`
/// and `ſ`. A pattern is compiled per row, so only the range's characters
/// inside [`CASED`] are read, and none of `[一-龥]`.
fn range_members(a: char, b: char, out: &mut Vec<ClassMember>) {
    let inside = |c: char| a <= c && c <= b;
    let mut forms = Vec::with_capacity(5);
    let mut outside = |c: char, to: &mut Vec<char>| {
        forms.clear();
        near(c, &mut forms);
        to.extend(forms.iter().copied().filter(|&f| !inside(f)));
    };
    let mut found = Vec::new();
    for &(lo, hi) in CASED {
        for c in lo.max(a)..=hi.min(b) {
            outside(c, &mut found);
        }
    }
    found.sort_unstable();
    found.dedup();
    // a one-letter folding the range reaches adds its character and that
    // folding's cases
    let mut added = Vec::new();
    for &(k, f) in ONE_LETTER {
        if inside(k) || inside(f) || found.binary_search(&f).is_ok() || added.contains(&f) {
            added.push(k);
            outside(f, &mut added);
        }
    }
    found.extend(added.into_iter().filter(|&c| !inside(c)));
    found.sort_unstable();
    found.dedup();
    let mut at = 0;
    while at < found.len() {
        let first = found[at];
        while found
            .get(at + 1)
            .is_some_and(|&n| n as u32 == found[at] as u32 + 1)
        {
            at += 1;
        }
        out.push(if first == found[at] {
            ClassMember::Single(first)
        } else {
            ClassMember::Range(first, found[at])
        });
        at += 1;
    }
}
