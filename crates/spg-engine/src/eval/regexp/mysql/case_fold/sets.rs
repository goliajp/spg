//! Folding the members of a set, and of the sets and set operators inside
//! it. A nested set is folded on its own, before it is negated and before
//! an operator of the enclosing set applies; that set is folded after its
//! operators: `[A--a]` matches `a`, `[A--[a]]` nothing. Folding an operator
//! takes the characters it leaves, which each set reports as it is folded,
//! so that no level is read twice. Sets already folded hold a character
//! with all its case-equivalents or with none, and so does what operators
//! make of them: only those of the characters the operands name themselves
//! can be missing.

use alloc::vec::Vec;

use super::super::super::ClassMember;
use super::super::set::{Op, Steps};
use super::held::Held;
use super::tables::{CASED, ONE_LETTER};
use super::{cased, fold_of, members, near};

/// Add to a set's members their case-equivalents; `held` takes the
/// characters the folded set matches.
pub(super) fn fold_set(set: &mut Vec<ClassMember>, mut held: Option<&mut Held>) {
    let mut added = Vec::new();
    for m in set.iter_mut() {
        match m {
            // `.` is such a set: what folds to nothing else adds no member
            ClassMember::Single(c) if cased(*c) => added.extend(
                members(*c, fold_of(*c))
                    .into_iter()
                    .filter(|other| other != c)
                    .map(ClassMember::Single),
            ),
            ClassMember::Single(_) => {}
            ClassMember::Range(a, b) => range_members(*a, *b, &mut added),
            ClassMember::InSet(_) | ClassMember::NotInSet(_) => {
                fold_nested(m, held.as_deref_mut());
            }
            ClassMember::Steps(steps) => {
                let mut named = Held::none();
                let left = fold_steps(steps, &mut named);
                equivalents(&named, &left, &mut added);
                if let Some(held) = &mut held {
                    held.join(&left);
                }
            }
        }
    }
    set.extend(added);
    if let Some(held) = held {
        set.iter().for_each(|m| hold_plain(m, held));
    }
}

/// [`fold_set`] of a set nested in another.
fn fold_nested(set: &mut ClassMember, held: Option<&mut Held>) {
    match (set, held) {
        (ClassMember::InSet(inner), held) => fold_set(inner, held),
        (ClassMember::NotInSet(inner), Some(held)) => {
            let mut left_out = Held::none();
            fold_set(inner, Some(&mut left_out));
            held.join_complement(&left_out);
        }
        (ClassMember::NotInSet(inner), None) => fold_set(inner, None),
        _ => {}
    }
}

fn hold_plain(member: &ClassMember, held: &mut Held) {
    match *member {
        ClassMember::Single(c) => held.add_range(c, c),
        ClassMember::Range(a, b) => held.add_range(a, b),
        _ => {}
    }
}

/// Fold the sets nested in the operands of set operators, and answer the
/// characters the operators leave; `named` takes those the operands name
/// outside any nested set.
fn fold_steps(steps: &mut Steps, named: &mut Held) -> Held {
    let mut left = Held::none();
    for (op, operand) in steps {
        let mut held = Held::none();
        for m in operand {
            match m {
                ClassMember::Steps(inner) => held.join(&fold_steps(inner, named)),
                ClassMember::InSet(_) | ClassMember::NotInSet(_) => {
                    fold_nested(m, Some(&mut held));
                }
                ClassMember::Single(_) | ClassMember::Range(..) => {
                    hold_plain(m, &mut held);
                    hold_plain(m, named);
                }
            }
        }
        match op {
            Op::Or => left.join(&held),
            Op::And => left.intersect(&held),
            Op::Minus => left.remove(&held),
        }
    }
    left
}

/// Of the case-equivalents of the characters `named`, those outside the set
/// `held` that have one of their own inside it.
fn equivalents(named: &Held, held: &Held, out: &mut Vec<ClassMember>) {
    let mut found = Vec::new();
    for c in named.chars() {
        let same = members(c, fold_of(c));
        if same.iter().any(|&c| held.has(c)) {
            found.extend(same.into_iter().filter(|&c| !held.has(c)));
        }
    }
    found.sort_unstable();
    found.dedup();
    push_runs(&found, out);
}

/// The case-equivalents of a range's characters that fall outside it,
/// one-letter foldings only, merged into runs: `[a-z]` adds `A-Z`, `K`
/// and `ſ`. A pattern is compiled per row, so only the range's characters
/// inside [`CASED`] are read, and none of `[一-龥]`.
pub(super) fn range_members(a: char, b: char, out: &mut Vec<ClassMember>) {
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
    push_runs(&found, out);
}

/// Sorted characters as members, neighbours merged into ranges.
fn push_runs(found: &[char], out: &mut Vec<ClassMember>) {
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
