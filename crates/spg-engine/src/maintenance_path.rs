//! The search path a maintenance operation's functions see. PostgreSQL 17
//! runs CREATE INDEX and CREATE or REFRESH MATERIALIZED VIEW with
//! `search_path` set to `pg_catalog, pg_temp`, so a function the operation
//! calls finds an unqualified name in its body only there: a role cannot
//! have a table's owner run its function by putting one of the same name
//! on the owner's path. The operation's own expression was resolved before,
//! on the session's path, and so was each function's signature.

#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
std::thread_local! {
    static MAINTAINING: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Run the maintenance operation `f`.
pub(crate) fn during<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "std")]
    {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                MAINTAINING.with(|m| m.set(self.0));
            }
        }
        let _restore = Restore(MAINTAINING.with(|m| m.replace(true)));
        f()
    }
    #[cfg(not(feature = "std"))]
    f()
}

/// Whether a maintenance operation is running on this thread.
pub(crate) fn maintaining() -> bool {
    #[cfg(feature = "std")]
    return MAINTAINING.with(core::cell::Cell::get);
    #[cfg(not(feature = "std"))]
    false
}

/// Run a function body `f`, on the maintenance path when an operation is
/// running.
pub(crate) fn body<R>(f: impl FnOnce() -> R) -> R {
    // a body's statements are its own, analysed as any other
    let f = || crate::unread::outer_checked::own(f);
    #[cfg(feature = "std")]
    // no schema at all: a user object in `public` shares its key with a
    // built-in's in `pg_catalog`, and the built-ins resolve off the path;
    // `pg_temp` comes after `pg_catalog`, so a temporary table shadows no built-in type
    if MAINTAINING.with(core::cell::Cell::get) {
        let path = alloc::vec::Vec::new();
        return spg_storage::name_context::with_search_path_at(
            path,
            (None, Some(true), alloc::vec::Vec::new()),
            f,
        );
    }
    f()
}

/// Run `f` off the maintenance path: a routine's own `SET search_path`
/// takes the place of the operation's.
pub(crate) fn lifted<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "std")]
    {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                MAINTAINING.with(|m| m.set(self.0));
            }
        }
        let _restore = Restore(MAINTAINING.with(|m| m.replace(false)));
        f()
    }
    #[cfg(not(feature = "std"))]
    f()
}
