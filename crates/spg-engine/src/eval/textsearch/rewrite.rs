//! `ts_rewrite(query, target, substitute)` as PostgreSQL 18.6 answers it.
//!
//! The query and the target are trees whose AND and OR nodes hold any number
//! of operands, nested ones flattened, each node's operands in a canonical
//! order: operators first, operands by the lexeme's legacy CRC-32 as a signed
//! number, larger first, a binary node's right operand first. A target
//! matches an equal node, or some of an AND's (OR's) operands, which give way
//! to the substitute as one more operand; the substitute is not searched.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_storage::TsQueryAst;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Not,
    And,
    Or,
    Phrase(u16),
}

impl Op {
    fn rank(self) -> u8 {
        match self {
            Self::Not => 1,
            Self::And => 2,
            Self::Or => 3,
            Self::Phrase(_) => 4,
        }
    }
}

#[derive(Clone)]
enum Node {
    Val {
        word: String,
        weight_mask: u8,
        crc: i32,
    },
    Op {
        op: Op,
        kids: Vec<Node>,
        fixed: bool,
    },
}

/// The legacy CRC-32 operands sort by: reflected table, high byte first.
fn legacy_crc(bytes: &[u8]) -> i32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        let mut c = ((crc >> 24) as u8 ^ b) as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        crc = c ^ (crc << 8);
    }
    (crc ^ 0xFFFF_FFFF) as i32
}

fn tree(q: &TsQueryAst) -> Node {
    let op = |op, kids| Node::Op {
        op,
        kids,
        fixed: false,
    };
    match q {
        TsQueryAst::Term { word, weight_mask } => Node::Val {
            word: word.clone(),
            weight_mask: *weight_mask,
            crc: legacy_crc(word.as_bytes()),
        },
        TsQueryAst::Not(x) => op(Op::Not, alloc::vec![tree(x)]),
        TsQueryAst::And(l, r) => op(Op::And, alloc::vec![tree(r), tree(l)]),
        TsQueryAst::Or(l, r) => op(Op::Or, alloc::vec![tree(r), tree(l)]),
        TsQueryAst::Phrase {
            left,
            right,
            distance,
        } => op(Op::Phrase(*distance), alloc::vec![tree(right), tree(left)]),
    }
}

/// Fold nested ANDs (ORs) into one node, each in its place.
fn flatten(n: &mut Node) {
    let Node::Op { op, kids, .. } = n else {
        return;
    };
    kids.iter_mut().for_each(flatten);
    if !matches!(op, Op::And | Op::Or) {
        return;
    }
    let mut out = Vec::with_capacity(kids.len());
    for k in kids.drain(..) {
        match k {
            Node::Op {
                op: inner,
                kids: grand,
                ..
            } if inner == *op => out.extend(grand),
            other => out.push(other),
        }
    }
    *kids = out;
}

fn compare(a: &Node, b: &Node) -> Ordering {
    match (a, b) {
        (Node::Op { .. }, Node::Val { .. }) => Ordering::Less,
        (Node::Val { .. }, Node::Op { .. }) => Ordering::Greater,
        (
            Node::Val {
                word: wa, crc: ca, ..
            },
            Node::Val {
                word: wb, crc: cb, ..
            },
        ) => cb.cmp(ca).then_with(|| wa.as_bytes().cmp(wb.as_bytes())),
        (
            Node::Op {
                op: oa, kids: ka, ..
            },
            Node::Op {
                op: ob, kids: kb, ..
            },
        ) => ob
            .rank()
            .cmp(&oa.rank())
            .then_with(|| kb.len().cmp(&ka.len()))
            .then_with(|| {
                ka.iter()
                    .zip(kb)
                    .map(|(x, y)| compare(x, y))
                    .find(|o| o.is_ne())
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| match (oa, ob) {
                (Op::Phrase(da), Op::Phrase(db)) => db.cmp(da),
                _ => Ordering::Equal,
            }),
    }
}

fn sort(n: &mut Node) {
    if let Node::Op { op, kids, .. } = n {
        kids.iter_mut().for_each(sort);
        if !matches!(op, Op::Phrase(_)) {
            kids.sort_by(compare);
        }
    }
}

fn fixed(mut n: Node) -> Node {
    if let Node::Op { fixed, .. } = &mut n {
        *fixed = true;
    }
    n
}

/// `n` with `target` replaced at `n` itself; `None` when replaced by nothing.
fn replace_here(n: Node, target: &Node, subs: Option<&Node>, found: &mut bool) -> Option<Node> {
    let equal = compare(&n, target).is_eq();
    match (n, target) {
        (n @ Node::Op { fixed: true, .. }, _) => Some(n),
        (n, _) if equal => {
            *found = true;
            subs.cloned().map(fixed)
        }
        (
            Node::Op {
                op,
                mut kids,
                fixed: false,
            },
            Node::Op {
                op: top,
                kids: tkids,
                ..
            },
        ) if op == *top && kids.len() > tkids.len() && !tkids.is_empty() => {
            // both lists are in order: one pass finds the target's operands
            let mut matched = alloc::vec![false; kids.len()];
            let (mut i, mut j) = (0, 0);
            while i < kids.len() && j < tkids.len() {
                match compare(&kids[i], &tkids[j]) {
                    Ordering::Equal => {
                        matched[i] = true;
                        i += 1;
                        j += 1;
                    }
                    Ordering::Less => i += 1,
                    Ordering::Greater => break,
                }
            }
            if j == tkids.len() {
                let mut flags = matched.into_iter();
                kids.retain(|_| !flags.next().unwrap_or(false));
                kids.extend(subs.cloned().map(fixed));
                kids.sort_by(compare);
                *found = true;
            }
            Some(Node::Op {
                op,
                kids,
                fixed: false,
            })
        }
        (n, _) => Some(n),
    }
}

fn replace(n: Node, target: &Node, subs: Option<&Node>, found: &mut bool) -> Option<Node> {
    let n = replace_here(n, target, subs, found)?;
    let Node::Op {
        op,
        kids,
        fixed: false,
    } = n
    else {
        return Some(n);
    };
    let mut kids: Vec<Node> = kids
        .into_iter()
        .filter_map(|k| replace(k, target, subs, found))
        .collect();
    match kids.len() {
        0 => None,
        1 if op != Op::Not => kids.pop(),
        _ => Some(Node::Op {
            op,
            kids,
            fixed: false,
        }),
    }
}

/// Back to binary: the first two operands joined, the last moved second.
fn query(n: Node) -> TsQueryAst {
    match n {
        Node::Val {
            word, weight_mask, ..
        } => TsQueryAst::Term { word, weight_mask },
        Node::Op { op, mut kids, .. } => {
            while kids.len() > 2 {
                let last = kids.pop().unwrap_or_else(|| unreachable!());
                let first_two: Vec<Node> = kids.drain(..2).collect();
                kids.insert(
                    0,
                    Node::Op {
                        op,
                        kids: first_two,
                        fixed: false,
                    },
                );
                kids.insert(1, last);
            }
            let mut it = kids.into_iter().map(query);
            let right = it.next().map(Box::new);
            let left = it.next().map(Box::new);
            match (op, left, right) {
                (Op::Not, _, Some(x)) => TsQueryAst::Not(x),
                (Op::And, Some(l), Some(r)) => TsQueryAst::And(l, r),
                (Op::Or, Some(l), Some(r)) => TsQueryAst::Or(l, r),
                (Op::Phrase(distance), Some(left), Some(right)) => TsQueryAst::Phrase {
                    left,
                    right,
                    distance,
                },
                _ => unreachable!("an operator keeps its operands"),
            }
        }
    }
}

/// `query` with `target` rewritten to `substitute`, the empty query when
/// everything was rewritten away.
pub(super) fn rewrite(q: &TsQueryAst, target: &TsQueryAst, substitute: &TsQueryAst) -> TsQueryAst {
    let empty = super::empty::tsquery_is_empty;
    if empty(q) || empty(target) {
        return q.clone();
    }
    let mut n = tree(q);
    flatten(&mut n);
    sort(&mut n);
    let mut t = tree(target);
    flatten(&mut t);
    sort(&mut t);
    let subs = (!empty(substitute)).then(|| tree(substitute));
    let mut found = false;
    match replace(n, &t, subs.as_ref(), &mut found) {
        Some(n) => query(n),
        None => super::empty::empty_query(),
    }
}
