use super::{BRANCH, Node, PersistentVec, Segments};
use alloc::{sync::Arc, vec::Vec};

/// The full tail as one leaf's elements: moved where this handle owns a
/// segment alone, copied where another handle still reads it.
pub(super) fn into_leaf<T: Clone>(tail: Arc<Segments<T>>) -> Vec<T> {
    let mut segs = Arc::unwrap_or_clone(tail);
    if segs.len() == 1
        && let Some(seg) = segs.pop()
    {
        return Arc::unwrap_or_clone(seg);
    }
    let mut leaf = Vec::with_capacity(BRANCH);
    for seg in segs {
        match Arc::try_unwrap(seg) {
            Ok(v) => leaf.extend(v),
            Err(shared) => leaf.extend_from_slice(&shared),
        }
    }
    leaf
}

impl<T: Clone> PersistentVec<T> {
    /// Keep elements in their original order, moving them out of exclusive
    /// nodes and cloning survivors only where another handle shares storage.
    pub(crate) fn into_retained(self, keep: impl FnMut(usize, &T) -> bool) -> Self {
        let mut retain = Retain {
            keep,
            position: 0,
            rows: Self::new(),
        };
        retain.visit_node(self.root);
        match Arc::try_unwrap(self.tail) {
            Ok(segments) => {
                for segment in segments {
                    match Arc::try_unwrap(segment) {
                        Ok(rows) => retain.move_survivors(rows),
                        Err(segment) => retain.clone_survivors(&segment),
                    }
                }
            }
            Err(tail) => {
                for segment in tail.iter() {
                    retain.clone_survivors(segment);
                }
            }
        }
        retain.rows
    }
}

struct Retain<T, F> {
    keep: F,
    position: usize,
    rows: PersistentVec<T>,
}

impl<T: Clone, F: FnMut(usize, &T) -> bool> Retain<T, F> {
    fn visit_node(&mut self, node: Arc<Node<T>>) {
        match Arc::try_unwrap(node) {
            Ok(Node::Internal(children)) => {
                for child in children {
                    self.visit_node(child);
                }
            }
            Ok(Node::Leaf(rows)) => self.move_survivors(rows),
            Err(shared) => self.visit_shared_node(&shared),
        }
    }

    fn visit_shared_node(&mut self, node: &Node<T>) {
        match node {
            Node::Internal(children) => {
                for child in children {
                    self.visit_shared_node(child);
                }
            }
            Node::Leaf(rows) => self.clone_survivors(rows),
        }
    }

    fn move_survivors(&mut self, rows: Vec<T>) {
        for row in rows {
            if self.keep_next(&row) {
                self.rows.push_mut(row);
            }
        }
    }

    fn clone_survivors(&mut self, rows: &[T]) {
        for row in rows {
            if self.keep_next(row) {
                self.rows.push_mut(row.clone());
            }
        }
    }

    fn keep_next(&mut self, row: &T) -> bool {
        let position = self.position;
        self.position += 1;
        (self.keep)(position, row)
    }
}
