//! The options a MySQL pattern sets for itself, as 9.7.4 reads them:
//! `(?i)` holds to the end of the group it stands in, branches after it
//! included, `(?i:…)` inside its own parentheses, and the letters after a
//! `-` are switched off. A later letter overrides an earlier one, and
//! either form overrides the match type.

use alloc::vec::Vec;

use super::super::flags::Groups;
use super::super::{ClassMember, EvalError, ReNode};
use super::{Anchors, LINE_TERMINATORS, case_fold, quantifier_without_operand, raised};

/// The letters an option group takes.
pub(super) const LETTERS: &[char] = &['i', 'd', 'm', 's', 'u', 'w', 'x', '-'];

#[derive(Clone, Copy, Debug)]
pub(in crate::eval::regexp) struct Modes {
    pub(super) ignore_case: bool,
    /// `.` matches a line terminator
    pub(super) dot_all: bool,
    pub(in crate::eval::regexp) anchors: Anchors,
}

impl Modes {
    pub(in crate::eval::regexp) fn dot(self) -> ReNode {
        if self.dot_all {
            return ReNode::AnyChar;
        }
        let terminators = if self.anchors.unix_lines {
            &['\n']
        } else {
            LINE_TERMINATORS
        };
        ReNode::Class {
            members: terminators
                .iter()
                .copied()
                .map(ClassMember::Single)
                .collect(),
            negated: true,
        }
    }
}

/// Read the option letters at `chars[at]`, after a `(?`: the modes they
/// leave, and the index of the `)` or `:` that ends them. `x` is left to
/// [`super::expanded`].
fn read(chars: &[char], mut at: usize, mut modes: Modes) -> Result<(Modes, usize), EvalError> {
    if !LETTERS.contains(&chars[at]) {
        return Err(quantifier_without_operand(&chars[..at]));
    }
    let mut on = true;
    loop {
        match chars.get(at) {
            Some('-') => on = false,
            Some('i') => modes.ignore_case = on,
            Some('s') => modes.dot_all = on,
            Some('m') => modes.anchors.multiline = on,
            Some('d') => modes.anchors.unix_lines = on,
            Some('u' | 'w' | 'x') => {}
            Some(')' | ':') => return Ok((modes, at)),
            _ => {
                return Err(raised(
                    "HY000",
                    "Invalid match mode flag in regular expression.".into(),
                ));
            }
        }
        at += 1;
    }
}

/// Set the options of the group `(?i:…)` whose letters start at
/// `chars[at]`; the index its body starts at.
#[inline(never)]
pub(in crate::eval::regexp) fn of_group(
    chars: &[char],
    at: usize,
    groups: &mut Groups,
) -> Result<usize, EvalError> {
    if let Some(modes) = groups.mysql {
        let (modes, end) = read(chars, at, modes)?;
        groups.mysql = Some(modes);
        return Ok(end + 1);
    }
    Ok(at)
}

/// At the `(` at `chars[*p]`: end the run of atoms `items[run..]`, and when
/// the parentheses hold options alone take those and answer true.
#[inline(never)]
pub(in crate::eval::regexp) fn open_paren(
    chars: &[char],
    p: &mut usize,
    items: &mut Vec<ReNode>,
    run: usize,
    groups: &mut Groups,
) -> Result<bool, EvalError> {
    end_run(items, run, groups);
    let (Some(modes), Some(&first)) = (groups.mysql, chars.get(*p + 2)) else {
        return Ok(false);
    };
    if chars[*p + 1] != '?' || !LETTERS.contains(&first) {
        return Ok(false);
    }
    let (modes, end) = read(chars, *p + 2, modes)?;
    if chars[end] == ':' {
        return Ok(false);
    }
    groups.mysql = Some(modes);
    *p = end + 1;
    Ok(true)
}

/// Fold the atoms `items[run..]`, which no group is among, if case is
/// ignored where they stand.
pub(in crate::eval::regexp) fn end_run(items: &mut Vec<ReNode>, run: usize, groups: &Groups) {
    if groups.mysql.is_some_and(|modes| modes.ignore_case) {
        case_fold::fold_run(items, run);
    }
}
