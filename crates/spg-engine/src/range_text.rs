//! The bounds of a range of `text` or `varchar` compare under the
//! database's collation, as PostgreSQL's do, unless the range type was
//! declared `C` or `POSIX`: `tr('a', 'B')` is a range under `en_US` and
//! misordered under `C`. Range comparisons are plain
//! functions of two values that cannot see the session, so the collation
//! is kept per thread for the statement, and each comparison of a range
//! of such a subtype says so on entry.

#[cfg(feature = "std")]
extern crate std;

use core::cmp::Ordering;

use spg_storage::{RangeKind, RangeSub};

#[cfg(feature = "std")]
std::thread_local! {
    /// The database's collation for this statement; `None` for byte order.
    static DATABASE: core::cell::RefCell<Option<alloc::string::String>> =
        const { core::cell::RefCell::new(None) };
    /// Whether the comparison running compares a collated range's bounds.
    static COLLATED: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// The collation this statement's database compares text under.
pub(crate) fn set_database(name: &str) {
    #[cfg(feature = "std")]
    DATABASE.with(|d| {
        let wanted = (!crate::collate::is_byte_wise(name)).then_some(name);
        if d.borrow().as_deref() != wanted {
            *d.borrow_mut() = wanted.map(alloc::string::String::from);
        }
    });
    #[cfg(not(feature = "std"))]
    let _ = name;
}

/// While it lives, a text bound compares as a range of `kind` orders it.
pub(crate) struct Entered(bool);

pub(crate) fn enter(kind: RangeKind) -> Entered {
    let collated = matches!(kind, RangeKind::Sub(RangeSub::Text | RangeSub::Varchar));
    #[cfg(feature = "std")]
    return Entered(COLLATED.with(|c| c.replace(collated)));
    #[cfg(not(feature = "std"))]
    Entered(collated)
}

/// [`enter`] for a range or multirange value; byte order for any other.
pub(crate) fn enter_value(v: &spg_storage::Value<'_>) -> Entered {
    match v {
        spg_storage::Value::Range { kind, .. } | spg_storage::Value::Multirange { kind, .. } => {
            enter(*kind)
        }
        _ => enter(RangeKind::Int4),
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        COLLATED.with(|c| c.set(self.0));
    }
}

/// Two text bounds of the range being compared.
pub(crate) fn cmp(a: &str, b: &str) -> Ordering {
    #[cfg(feature = "std")]
    if COLLATED.with(core::cell::Cell::get)
        && let Some(ord) = DATABASE.with(|d| {
            let d = d.borrow();
            crate::collate::compare(d.as_deref()?, a, b)
        })
    {
        return ord;
    }
    a.as_bytes().cmp(b.as_bytes())
}

/// The sort key of a bound of a range of `kind`: under a collated
/// database a text bound sorts by the collation's key, and `None` asks
/// for the plain key.
pub(crate) fn bound_key(
    kind: RangeKind,
    v: &spg_storage::Value<'_>,
) -> Option<crate::orderby::OrderKey> {
    let spg_storage::Value::Text(s) = v else {
        return None;
    };
    if !matches!(kind, RangeKind::Sub(RangeSub::Text | RangeSub::Varchar)) {
        return None;
    }
    #[cfg(feature = "std")]
    return DATABASE
        .with(|d| crate::collate::sort_key(d.borrow().as_deref()?, s))
        .map(crate::orderby::OrderKey::Bytes);
    #[cfg(not(feature = "std"))]
    None
}
