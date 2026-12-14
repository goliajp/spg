//! Case-insensitive matching as MySQL's regular expressions do it: two
//! characters match when their Unicode case foldings agree, so `ǅ`
//! matches `ǆ`, `ſ` matches `s`, and `ß`, which folds to `ss`, matches
//! the two letters `ss` in either direction. Unlike PostgreSQL's
//! pattern-side forms (`fold.rs`), the relation is symmetric.
//!
//! A run of pattern letters folding to what one character folds to is
//! matched left to right without overlaps: `sss` takes the first two
//! letters as the run.

use alloc::vec::Vec;

mod tables;
#[cfg(test)]
mod tests;

use tables::{CASED, FOLDS, MANY, ONE_LETTER, PAIRS};

use super::super::{ClassMember, ReNode, variable_length};

/// The folding of `c`: one character, or the letters of a multi-letter
/// folding.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Fold {
    One(char),
    Many(&'static str),
}

fn fold_of(c: char) -> Fold {
    if c.is_ascii() {
        return Fold::One(c.to_ascii_lowercase());
    }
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

/// Whether `c` lies in a [`CASED`] span; a character outside them is its
/// own folding and no other character's.
fn cased(c: char) -> bool {
    let at = CASED.partition_point(|&(_, hi)| hi < c);
    CASED.get(at).is_some_and(|&(lo, _)| lo <= c)
}

/// The characters whose folding is the letters `run`.
fn folding_to(run: &[char]) -> impl Iterator<Item = char> + '_ {
    let from = MANY.partition_point(|&(f, _)| f.chars().lt(run.iter().copied()));
    MANY[from..]
        .iter()
        .take_while(|&&(f, _)| f.chars().eq(run.iter().copied()))
        .map(|&(_, k)| k)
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
    if c.is_ascii() {
        return ascii_members(c);
    }
    let f = match fold {
        Fold::One(f) => f,
        // only the characters [`MANY`] lists fold to several letters
        Fold::Many(letters) => {
            let from = MANY.partition_point(|&(to, _)| to < letters);
            return MANY[from..]
                .iter()
                .take_while(|&&(to, _)| to == letters)
                .map(|&(_, k)| k)
                .collect();
        }
    };
    let mut found = Vec::new();
    near(c, &mut found);
    near(f, &mut found);
    // of the characters with a one-letter folding of their own, those with
    // this one and what their cases reach
    ONE_LETTER
        .iter()
        .filter(|&&(_, to)| to == f)
        .for_each(|&(k, _)| near(k, &mut found));
    found.retain(|&m| fold_of(m) == fold);
    found.sort_unstable();
    found.dedup();
    found
}

/// [`members`] of an ASCII character, read without the case tables: its
/// two cases, and the only characters folding to an ASCII letter, `ſ` to
/// `s` and the kelvin sign to `k`, which sort after ASCII.
fn ascii_members(c: char) -> Vec<char> {
    let low = c.to_ascii_lowercase();
    let mut found = alloc::vec![c.to_ascii_uppercase(), low];
    found.dedup();
    match low {
        's' => found.push('\u{17F}'),
        'k' => found.push('\u{212A}'),
        _ => {}
    }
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
    if !cased(c) {
        return ReNode::Literal(c);
    }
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
    let mut letters = [' '; 3];
    let mut n = 0;
    for item in items.iter().take(3) {
        let ReNode::Literal(c) = item else { break };
        let Fold::One(f) = fold_of(*c) else { break };
        letters[n] = f;
        n += 1;
    }
    // a pattern may be compiled per row: most runs stop here
    if n < 2 || PAIRS.binary_search(&(letters[0], letters[1])).is_err() {
        return None;
    }
    (2..=n).rev().find_map(|len| {
        let chars: Vec<char> = folding_to(&letters[..len]).collect();
        (!chars.is_empty()).then_some((len, chars))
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
        ReNode::Concat(items) => fold_run(items),
        ReNode::Alt(items) => items.iter_mut().for_each(fold_case),
        ReNode::Backref { ci, .. } => *ci = Some(simple),
        _ => {}
    }
}

fn fold_run(items: &mut Vec<ReNode>) {
    let mut at = 0;
    while at < items.len() {
        if let Some((taken, chars)) = spelled(&items[at..]) {
            let mut letters: Vec<ReNode> = items.drain(at..at + taken).collect();
            letters.iter_mut().for_each(fold_case);
            let run = ReNode::Alt(alloc::vec![ReNode::Concat(letters), class(chars)]);
            items.insert(at, run);
        } else {
            fold_case(&mut items[at]);
        }
        at += 1;
    }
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
