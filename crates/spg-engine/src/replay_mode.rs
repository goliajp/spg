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
    }

    struct Restore(bool);

    impl Drop for Restore {
        fn drop(&mut self) {
            REPLAYING.with(|r| r.set(self.0));
        }
    }

    pub fn replaying_committed<R>(run: impl FnOnce() -> R) -> R {
        let _restore = Restore(REPLAYING.with(|r| r.replace(true)));
        run()
    }

    pub(crate) fn active() -> bool {
        REPLAYING.with(Cell::get)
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
}

pub(crate) use imp::active;
/// Run `run`, a statement the log replays, with the refusals a newer
/// build added at analysis left out.
pub use imp::replaying_committed;
