//! The names a statement may write for a collation `CREATE COLLATION`
//! made, and the name each one is performed as.
//!
//! A column resolves its collation once, when it is declared, and keeps
//! the performed name. A name in an expression — a query's, or one a
//! view, index or CHECK keeps as text — is read when the expression runs,
//! so the statement running it sets this table for its thread (a sort's
//! helper threads compare keys built on this one). Every name-taking entry
//! of `collate` reads it first. Empty, and free, when there are none.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "std")]
extern crate std;

/// Whether two locale names differ only in their UTF-8 suffix.
pub(crate) fn same_utf8_locale(a: &str, b: &str) -> bool {
    fn utf8_base(name: &str) -> Option<&str> {
        name.strip_suffix(".utf8")
            .or_else(|| name.strip_suffix(".UTF-8"))
    }
    utf8_base(a).zip(utf8_base(b)).is_some_and(|(a, b)| a == b)
}

/// How an ORDER BY key's collation written `pg_catalog.name` starts; the
/// name it performs is the one after it.
pub(crate) const IN_CATALOG: &str = "pg_catalog\0";

/// `(name as written, performed as)`.
pub(crate) type Names = Vec<(String, String)>;

#[cfg(feature = "std")]
std::thread_local! {
    static NAMES: core::cell::RefCell<Names> = const { core::cell::RefCell::new(Vec::new()) };
}

/// Make `names` the ones this thread's statement can write.
#[cfg(feature = "std")]
pub(crate) fn install(names: Names) {
    NAMES.with(|n| *n.borrow_mut() = names);
}

#[cfg(not(feature = "std"))]
pub(crate) fn install(_names: Names) {}

/// What `name` is performed as.
#[cfg(feature = "std")]
pub(crate) fn performed(name: &str) -> Cow<'_, str> {
    let name = name.strip_prefix(IN_CATALOG).unwrap_or(name);
    NAMES.with(|n| {
        let n = n.borrow();
        let trimmed = name.trim().trim_matches('"');
        match n.iter().find(|(written, _)| written == trimmed) {
            Some((_, spec)) => Cow::Owned(spec.clone()),
            None => Cow::Borrowed(name),
        }
    })
}

#[cfg(not(feature = "std"))]
pub(crate) fn performed(name: &str) -> Cow<'_, str> {
    Cow::Borrowed(name.strip_prefix(IN_CATALOG).unwrap_or(name))
}

/// Whether `name` is one this thread's statement can write for a collation
/// `CREATE COLLATION` made.
pub(crate) fn made(name: &str) -> bool {
    matches!(performed(name), Cow::Owned(_))
}
