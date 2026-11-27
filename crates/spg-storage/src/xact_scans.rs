//! The scans this thread has run since its statement began, by table and
//! by index: the engine folds them into its session's transaction, which
//! `pg_stat_xact_user_tables` reports as PostgreSQL's backend-local
//! counters. A build without threads keeps none.

use alloc::collections::BTreeMap;
use alloc::string::String;

/// Scans and rows, by the table's or the index's key.
#[derive(Debug, Default, Clone)]
pub struct ScanTally {
    pub tables: BTreeMap<String, (u64, u64)>,
    pub indexes: BTreeMap<String, (u64, u64)>,
}

#[cfg(feature = "std")]
std::thread_local! {
    static TALLY: core::cell::RefCell<ScanTally> = core::cell::RefCell::new(ScanTally::default());
}

fn add(map: &mut BTreeMap<String, (u64, u64)>, key: &str, scans: u64, rows: u64) {
    match map.get_mut(key) {
        Some(e) => *e = (e.0.saturating_add(scans), e.1.saturating_add(rows)),
        None => {
            map.insert(String::from(key), (scans, rows));
        }
    }
}

#[cfg_attr(not(feature = "std"), allow(unused_variables))]
pub(crate) fn note_table(key: &str, scans: u64, rows: u64) {
    #[cfg(feature = "std")]
    TALLY.with(|t| add(&mut t.borrow_mut().tables, key, scans, rows));
}

#[cfg_attr(not(feature = "std"), allow(unused_variables))]
pub(crate) fn note_index(key: &str, scans: u64, rows: u64) {
    #[cfg(feature = "std")]
    TALLY.with(|t| add(&mut t.borrow_mut().indexes, key, scans, rows));
}

/// What this thread has counted, leaving it empty.
#[must_use]
pub fn take_scan_tally() -> ScanTally {
    #[cfg(feature = "std")]
    return TALLY.with(|t| core::mem::take(&mut *t.borrow_mut()));
    #[cfg(not(feature = "std"))]
    return ScanTally::default();
}

/// A copy of what this thread has counted so far.
#[must_use]
pub fn peek_scan_tally() -> ScanTally {
    #[cfg(feature = "std")]
    return TALLY.with(|t| t.borrow().clone());
    #[cfg(not(feature = "std"))]
    return ScanTally::default();
}

/// Merge `other` into `into`.
pub fn merge_scan_tally(into: &mut ScanTally, other: ScanTally) {
    for (k, (s, r)) in other.tables {
        add(&mut into.tables, &k, s, r);
    }
    for (k, (s, r)) in other.indexes {
        add(&mut into.indexes, &k, s, r);
    }
}
