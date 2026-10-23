//! The large objects as the running statement found them. A read of one,
//! `lo_get` or `lo_open` for reading, sees it as of the statement's start
//! on PostgreSQL 18.6, while a write sees the writes before it: an object
//! the statement created reads as missing, and one it changed or unlinked
//! reads as it was. The database is kept here before the statement first
//! changes one, and a statement that fails outside a transaction takes its
//! changes to them back.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use spg_storage::Catalog;

#[cfg(not(feature = "std"))]
use crate::sync::Lock;

/// The database before the statement's first change to a large object, and
/// each object it changed.
struct Found {
    before: Option<Catalog>,
    changed: BTreeSet<u32>,
}

impl Found {
    const fn new() -> Self {
        Self {
            before: None,
            changed: BTreeSet::new(),
        }
    }
}

// per thread, as `stmt_sequences` keeps its copies
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
std::thread_local! {
    static FOUND: core::cell::RefCell<Found> = const { core::cell::RefCell::new(Found::new()) };
}

#[cfg(feature = "std")]
fn with<R>(f: impl FnOnce(&mut Found) -> R) -> R {
    FOUND.with(|b| f(&mut b.borrow_mut()))
}

#[cfg(not(feature = "std"))]
static FOUND: Lock<Found> = Lock::new(Found::new());

#[cfg(not(feature = "std"))]
fn with<R>(f: impl FnOnce(&mut Found) -> R) -> R {
    f(&mut FOUND.lock())
}

/// A statement begins.
pub(crate) fn clear() {
    with(|f| *f = Found::new());
}

/// A large object is about to change in `now`, the database as it stands.
pub(crate) fn keep(now: &Catalog) {
    with(|f| {
        if f.before.is_none() {
            f.before = Some(now.clone());
        }
    });
}

/// `oid` changed, or is about to.
pub(crate) fn mark(oid: u32) {
    with(|f| {
        f.changed.insert(oid);
    });
}

/// `oid`'s bytes as the statement found them, given the database `now`.
pub(crate) fn as_found(oid: u32, now: &Catalog) -> Option<Vec<u8>> {
    with(|f| match &f.before {
        Some(before) if f.changed.contains(&oid) => before.large_object(oid).map(<[u8]>::to_vec),
        _ => now.large_object(oid).map(<[u8]>::to_vec),
    })
}

/// The database before the statement changed a large object, and each one
/// it changed; `None` if it changed none.
pub(crate) fn take() -> Option<(Catalog, BTreeSet<u32>)> {
    with(|f| {
        let found = core::mem::replace(f, Found::new());
        found.before.map(|b| (b, found.changed))
    })
}
