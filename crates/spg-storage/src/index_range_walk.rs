//! An ordered walk of a single-column B-tree between two bounds.

use alloc::boxed::Box;
use core::ops::Bound;

use crate::posting::PostingList;
use crate::{Index, IndexKey, IndexKind};

type Walk<'a> = Box<dyn Iterator<Item = (&'a IndexKey, &'a PostingList)> + 'a>;

impl Index {
    /// The keys between `lo` and `hi`, ascending or (`desc`) descending,
    /// reached in `O(log N)` rather than by walking the tree from one end.
    /// `None` for anything but a single-column B-tree.
    #[must_use]
    pub fn iter_range(
        &self,
        lo: Bound<IndexKey>,
        hi: Bound<IndexKey>,
        desc: bool,
    ) -> Option<Walk<'_>> {
        let IndexKind::BTree(m) = &self.kind else {
            return None;
        };
        if !desc {
            return Some(Box::new(m.range(lo.as_ref(), hi.as_ref())));
        }
        let above = move |k: &IndexKey| match &hi {
            Bound::Included(h) => k > h,
            Bound::Excluded(h) => k >= h,
            Bound::Unbounded => false,
        };
        let below = move |k: &IndexKey| match &lo {
            Bound::Included(l) => k < l,
            Bound::Excluded(l) => k <= l,
            Bound::Unbounded => false,
        };
        Some(Box::new(m.range_rev_by(above, below)))
    }
}
