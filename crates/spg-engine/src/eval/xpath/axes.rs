//! The thirteen axes, each listed in its own direction: a reverse axis
//! nearest node first.

use alloc::vec::Vec;

use super::dom::{Doc, Kind};
use super::syntax::Axis;

/// A node, or (`ns > 0`) the `ns`-th namespace node of element `id`;
/// ordered as the document is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct NRef {
    pub id: usize,
    pub ns: usize,
}

impl NRef {
    pub fn node(id: usize) -> Self {
        NRef { id, ns: 0 }
    }
}

fn descendants(doc: &Doc, id: usize, out: &mut Vec<NRef>) {
    for c in doc.xchildren(id) {
        out.push(NRef::node(c));
        descendants(doc, c, out);
    }
}

fn siblings(doc: &Doc, id: usize) -> (Vec<usize>, Vec<usize>) {
    let Some(parent) = doc.nodes[id].parent else {
        return (Vec::new(), Vec::new());
    };
    if matches!(doc.kind(id), Kind::Attribute(..)) {
        return (Vec::new(), Vec::new());
    }
    let all: Vec<usize> = doc.xchildren(parent).collect();
    let at = all.iter().position(|&c| c == id).unwrap_or(0);
    let mut before = all[..at].to_vec();
    before.reverse();
    (before, all[at + 1..].to_vec())
}

/// `n`'s parent: an attribute's or namespace node's is its element.
fn parent(doc: &Doc, n: NRef) -> Option<usize> {
    if n.ns > 0 {
        Some(n.id)
    } else {
        doc.nodes[n.id].parent
    }
}

pub(super) fn walk(doc: &Doc, n: NRef, axis: Axis) -> Vec<NRef> {
    let mut out = Vec::new();
    let is_attr = n.ns > 0 || matches!(doc.kind(n.id), Kind::Attribute(..));
    match axis {
        Axis::Itself => out.push(n),
        Axis::Child if n.ns == 0 => out.extend(doc.xchildren(n.id).map(NRef::node)),
        Axis::Descendant | Axis::DescendantOrSelf if n.ns == 0 => {
            if axis == Axis::DescendantOrSelf {
                out.push(n);
            }
            descendants(doc, n.id, &mut out);
        }
        Axis::DescendantOrSelf => out.push(n),
        Axis::Parent => out.extend(parent(doc, n).map(NRef::node)),
        Axis::Ancestor | Axis::AncestorOrSelf => {
            if axis == Axis::AncestorOrSelf {
                out.push(n);
            }
            let mut at = parent(doc, n);
            while let Some(p) = at {
                out.push(NRef::node(p));
                at = doc.nodes[p].parent;
            }
        }
        Axis::Attribute if n.ns == 0 => {
            out.extend(doc.nodes[n.id].attrs.iter().map(|&a| NRef::node(a)))
        }
        Axis::Namespace if n.ns == 0 && doc.is_element(n.id) => {
            out.extend((1..=doc.ns_nodes(n.id).len()).map(|k| NRef { id: n.id, ns: k }));
        }
        Axis::FollowingSibling if !is_attr => {
            out.extend(siblings(doc, n.id).1.into_iter().map(NRef::node))
        }
        Axis::PrecedingSibling if !is_attr => {
            out.extend(siblings(doc, n.id).0.into_iter().map(NRef::node))
        }
        Axis::Following if !is_attr => {
            let mut at = Some(n.id);
            while let Some(cur) = at {
                for s in siblings(doc, cur).1 {
                    out.push(NRef::node(s));
                    descendants(doc, s, &mut out);
                }
                at = doc.nodes[cur].parent;
            }
        }
        Axis::Preceding => {
            let mut at = if is_attr { parent(doc, n) } else { Some(n.id) };
            while let Some(cur) = at {
                for s in siblings(doc, cur).0 {
                    let mut sub = Vec::new();
                    descendants(doc, s, &mut sub);
                    out.extend(sub.into_iter().rev());
                    out.push(NRef::node(s));
                }
                at = doc.nodes[cur].parent;
            }
        }
        _ => {}
    }
    out
}
