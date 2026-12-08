//! Whether the statement running on this thread is one a log replays: it
//! committed when it first ran, possibly under an older build that
//! accepted what this one refuses when it analyses a statement. Such a
//! refusal is not applied to it, or recovery would drop rows a client was
//! told were committed.

#[cfg(feature = "std")]
mod imp {
    extern crate std;

    use core::cell::Cell;

    std::thread_local! {
        static REPLAYING: Cell<bool> = const { Cell::new(false) };
        static OLDER: Cell<bool> = const { Cell::new(false) };
        static STORED: Cell<bool> = const { Cell::new(false) };
    }

    struct Restore(&'static std::thread::LocalKey<Cell<bool>>, bool);

    impl Drop for Restore {
        fn drop(&mut self) {
            self.0.with(|r| r.set(self.1));
        }
    }

    pub fn replaying_committed<R>(run: impl FnOnce() -> R) -> R {
        let _restore = Restore(&REPLAYING, REPLAYING.with(|r| r.replace(true)));
        run()
    }

    pub(crate) fn active() -> bool {
        REPLAYING.with(Cell::get)
    }

    #[must_use]
    pub(crate) fn running_stored() -> impl Sized {
        Restore(&STORED, STORED.with(|r| r.replace(true)))
    }

    pub(crate) fn stored() -> bool {
        STORED.with(Cell::get)
    }

    pub(crate) fn set_older_release(on: bool) {
        OLDER.with(|o| o.set(on));
    }

    pub(crate) fn older_release() -> bool {
        OLDER.with(Cell::get)
    }
}

#[cfg(not(feature = "std"))]
mod imp {
    pub fn replaying_committed<R>(run: impl FnOnce() -> R) -> R {
        run()
    }

    pub(crate) const fn active() -> bool {
        false
    }

    pub(crate) fn running_stored() -> impl Sized {}

    pub(crate) const fn stored() -> bool {
        false
    }

    pub(crate) fn set_older_release(_on: bool) {}

    pub(crate) const fn older_release() -> bool {
        false
    }
}

pub(crate) use imp::active;
/// Run `run`, a statement the log replays, with the refusals a newer
/// build added at analysis left out.
pub use imp::replaying_committed;
/// Whether the statement running on this thread is one a release before
/// this one logged: a call resolves as that release resolved it, and no
/// construct or GROUP BY key is judged before a row.
pub(crate) use imp::{older_release, set_older_release};
/// While the value `running_stored` answers lives, a view's or a routine's
/// stored body runs on this thread, and its collation names resolve as the
/// release that stored it resolved them; `stored` says whether one does.
pub(crate) use imp::{running_stored, stored};
