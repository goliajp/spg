use alloc::vec::Vec;

use crate::persistent_btree::PersistentBTreeMap;

/// Compact in-progress set. Stored as a sorted `Vec<u64>` so the
/// `contains` check is a binary search — O(log n) and zero
/// allocation per lookup. We expect `n` to be tens at most (the
/// active transaction count); for that range bsearch beats a
/// hashset by a wide margin on both wall-clock and cache.
///
/// When `n` blows past ~1k (which would mean a runaway leak — every
/// real OLTP workload caps at a few dozen concurrent writers) we
/// would consider a roaring-bitmap-style sparse representation;
/// not needed at v7.37.15.0 scale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InProgressSet {
    sorted: Vec<u64>,
    aborted: Option<PersistentBTreeMap<u64, ()>>,
}

impl InProgressSet {
    /// Construct from a pre-sorted slice. The caller must verify
    /// monotonic order; debug builds assert.
    #[must_use]
    pub fn from_sorted(sorted: Vec<u64>) -> Self {
        debug_assert!(
            sorted.windows(2).all(|w| w[0] < w[1]),
            "InProgressSet::from_sorted requires strictly monotonic input"
        );
        Self {
            sorted,
            aborted: None,
        }
    }

    /// Empty set — no transactions in flight. The default for
    /// a snapshot taken in a quiescent moment.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            sorted: Vec::new(),
            aborted: None,
        }
    }

    /// v7.39 (round 518) — the ids, in order. `txid_current_snapshot()`
    /// renders them as PG's `xip_list`.
    #[must_use]
    pub fn ids(&self) -> &[u64] {
        &self.sorted
    }

    /// True iff `xid` is one of the in-flight transactions.
    /// Binary search; O(log n).
    #[must_use]
    pub fn contains(&self, xid: u64) -> bool {
        self.sorted.binary_search(&xid).is_ok()
    }

    pub(super) fn excludes(&self, xid: u64) -> bool {
        self.contains(xid)
            || self
                .aborted
                .as_ref()
                .is_some_and(|set| set.get(&xid).is_some())
    }

    pub(super) fn set_aborted(&mut self, versions: PersistentBTreeMap<u64, ()>) {
        self.aborted = (!versions.is_empty()).then_some(versions);
    }

    /// Number of in-flight transactions captured.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sorted.len()
    }

    /// True iff no transactions were in flight at capture time.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sorted.is_empty()
    }
}
