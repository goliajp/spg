//! `tsvector @@ tsquery` under a phrase operator, which PostgreSQL 18.6
//! answers by positions: each operand matches at a set of positions, the
//! last one its match covers, and `a <N> b` where `b` matches `N` plus
//! `b`'s own width after a match of `a`. Under a phrase `!x` matches
//! wherever `x` does not, `x & y` where both match at the same position
//! and `x | y` where either does, the narrower aligned to the wider's end;
//! an operand that matches nowhere counts as no wider than a lexeme.

use alloc::vec::Vec;

use spg_storage::{TsLexeme, TsQueryAst};

/// Where an operand matches: the positions in `at`, or every position but
/// those when `negated`, and how many positions its match spans before the last.
struct Matches {
    at: Vec<u32>,
    negated: bool,
    width: u32,
}

impl Matches {
    const NOWHERE: Self = Self {
        at: Vec::new(),
        negated: false,
        width: 0,
    };

    fn nowhere(&self) -> bool {
        !self.negated && self.at.is_empty()
    }
}

/// Whether the phrase `q` matches anywhere in `vec`.
pub(super) fn matches(vec: &[TsLexeme], q: &TsQueryAst) -> bool {
    !eval(vec, q).nowhere()
}

fn eval(vec: &[TsLexeme], q: &TsQueryAst) -> Matches {
    match q {
        TsQueryAst::Term { word, weight_mask } => {
            let mut at: Vec<u32> = super::matching_lexemes(vec, word, *weight_mask)
                .flat_map(|l| l.positions.iter())
                .filter(|p| super::weighs(weight_mask & 0x0f, p))
                .map(|p| u32::from(p.pos))
                .collect();
            at.sort_unstable();
            at.dedup();
            Matches {
                at,
                negated: false,
                width: 0,
            }
        }
        TsQueryAst::Not(x) => {
            let m = eval(vec, x);
            Matches {
                negated: !m.negated,
                ..m
            }
        }
        TsQueryAst::And(l, r) | TsQueryAst::Or(l, r) => {
            let (mut l, mut r) = (eval(vec, l), eval(vec, r));
            let both = matches!(q, TsQueryAst::And(..));
            // an operand matching nowhere fails an `&` and is of no width under a `|`
            for m in [&mut l, &mut r] {
                if m.nowhere() {
                    if both {
                        return Matches::NOWHERE;
                    }
                    m.width = 0;
                }
            }
            let width = l.width.max(r.width);
            let (ls, rs) = (width - l.width, width - r.width);
            combine(l, ls, r, rs, both, width)
        }
        TsQueryAst::Phrase {
            left,
            right,
            distance,
        } => {
            let (l, r) = (eval(vec, left), eval(vec, right));
            if l.nowhere() || r.nowhere() {
                return Matches::NOWHERE;
            }
            let width = u32::from(*distance) + l.width + r.width;
            let shift = u32::from(*distance) + r.width;
            combine(l, shift, r, 0, true, width)
        }
    }
}

/// `l` and `r` moved on by their shifts, then where both match (`both`) or either does.
fn combine(l: Matches, ls: u32, r: Matches, rs: u32, both: bool, width: u32) -> Matches {
    let shifted = |m: &Matches, s: u32| m.at.iter().map(|p| p + s).collect::<Vec<_>>();
    let (a, b) = (shifted(&l, ls), shifted(&r, rs));
    let has = |v: &[u32], p: &u32| v.binary_search(p).is_ok();
    let only = |x: &[u32], y: &[u32]| x.iter().copied().filter(|p| !has(y, p)).collect::<Vec<_>>();
    let union = |x: &[u32], y: &[u32]| {
        let mut u = [x, y].concat();
        u.sort_unstable();
        u.dedup();
        u
    };
    let common = |x: &[u32], y: &[u32]| x.iter().copied().filter(|p| has(y, p)).collect::<Vec<_>>();
    // a negated set is the complement of its positions
    let (at, negated) = match (l.negated, r.negated, both) {
        (false, false, true) => (common(&a, &b), false),
        (false, false, false) => (union(&a, &b), false),
        (true, true, true) => (union(&a, &b), true),
        (true, true, false) => (common(&a, &b), true),
        (true, false, true) => (only(&b, &a), false),
        (false, true, true) => (only(&a, &b), false),
        (true, false, false) => (only(&a, &b), true),
        (false, true, false) => (only(&b, &a), true),
    };
    Matches { at, negated, width }
}
