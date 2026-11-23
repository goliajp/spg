//! Per-index scan counters, the numbers behind `pg_stat_user_indexes`.

use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};

/// How often one index answered a scan, and how many rows it returned.
///
/// Held behind an `Arc` that every copy of the index shares, so a scan
/// through a transaction's copy of the table counts whether or not that
/// transaction commits, as PostgreSQL's statistics do. An index dropped
/// and created again under the same name gets a new one and starts from
/// zero, as the new index's new oid does there; a rebuild of the same
/// index keeps it.
#[derive(Debug, Default)]
pub struct IndexUsage {
    scans: AtomicU64,
    tuples: AtomicU64,
    /// Microseconds since the epoch, from the statement's clock reading;
    /// 0 = never scanned.
    last_scan_us: AtomicI64,
}

impl IndexUsage {
    pub(crate) fn note(&self, scans: u64, returned: u64) {
        self.scans.fetch_add(scans, Ordering::Relaxed);
        self.tuples.fetch_add(returned, Ordering::Relaxed);
        self.last_scan_us
            .store(crate::statement_micros(), Ordering::Relaxed);
    }

    /// Scans, rows and the last time, to be read back by [`Self::set`].
    #[must_use]
    pub fn values(&self) -> [i64; 3] {
        let n = |c: &AtomicU64| i64::try_from(c.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
        let last = self.last_scan_us.load(Ordering::Relaxed);
        [n(&self.scans), n(&self.tuples), last]
    }

    /// What is missing is 0.
    pub fn set(&self, v: &[i64]) {
        let at = |i: usize| v.get(i).copied().unwrap_or(0);
        let n = |i| u64::try_from(at(i)).unwrap_or(0);
        self.scans.store(n(0), Ordering::Relaxed);
        self.tuples.store(n(1), Ordering::Relaxed);
        self.last_scan_us.store(at(2), Ordering::Relaxed);
    }

    #[must_use]
    pub fn scans(&self) -> u64 {
        self.scans.load(Ordering::Relaxed)
    }

    /// Rows the scans returned: PostgreSQL's `idx_tup_read`, and its
    /// `idx_tup_fetch` too, since every row an index here returns is a
    /// live row read from the table.
    #[must_use]
    pub fn tuples(&self) -> u64 {
        self.tuples.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn last_scan_us(&self) -> Option<i64> {
        match self.last_scan_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(us),
        }
    }
}
