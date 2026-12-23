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
        static PRINTED: Cell<bool> = const { Cell::new(false) };
        static OLDER: Cell<bool> = const { Cell::new(false) };
        static BODY: Cell<u8> = const { Cell::new(CLIENT) };
    }

    const CLIENT: u8 = 0;
    const OLDER_BODY: u8 = 1;
    const NEW_BODY: u8 = 2;
    const DYNAMIC: u8 = 3;
    const OLDER_BODY_DYNAMIC: u8 = 4;

    struct RestoreBody(u8);

    impl Drop for RestoreBody {
        fn drop(&mut self) {
            BODY.with(|b| b.set(self.0));
        }
    }

    fn running(kind: u8) -> impl Sized {
        RestoreBody(BODY.with(|b| b.replace(kind)))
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

    pub fn reading_printed<R>(run: impl FnOnce() -> R) -> R {
        let _restore = Restore(&PRINTED, PRINTED.with(|r| r.replace(true)));
        run()
    }

    pub(crate) fn printed() -> bool {
        PRINTED.with(Cell::get)
    }

    #[must_use]
    pub(crate) fn running_stored(older: bool) -> impl Sized {
        running(if older { OLDER_BODY } else { NEW_BODY })
    }

    #[must_use]
    pub(crate) fn running_client() -> impl Sized {
        running(if older_body() {
            OLDER_BODY_DYNAMIC
        } else {
            DYNAMIC
        })
    }

    fn older_body() -> bool {
        BODY.with(|b| matches!(b.get(), OLDER_BODY | OLDER_BODY_DYNAMIC))
    }

    pub(crate) fn older_writer() -> bool {
        older_release() || older_body()
    }

    pub(crate) fn stored() -> bool {
        BODY.with(Cell::get) == OLDER_BODY
    }

    pub(crate) fn in_new_body() -> bool {
        BODY.with(Cell::get) == NEW_BODY
    }

    pub(crate) fn nested() -> bool {
        BODY.with(Cell::get) != CLIENT
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct Reading(u8);

    pub(crate) fn reading() -> Reading {
        Reading(BODY.with(Cell::get))
    }

    #[must_use]
    pub(crate) fn running_as(r: Reading) -> impl Sized {
        running(r.0)
    }

    pub(crate) fn set_older_release(on: bool) {
        OLDER.with(|o| o.set(on));
    }

    pub(crate) fn older_release() -> bool {
        OLDER.with(Cell::get)
    }

    #[must_use]
    pub(crate) fn this_release() -> impl Sized {
        Restore(&OLDER, OLDER.with(|o| o.replace(false)))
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

    pub fn reading_printed<R>(run: impl FnOnce() -> R) -> R {
        run()
    }

    pub(crate) const fn printed() -> bool {
        false
    }

    pub(crate) fn running_stored(_older: bool) -> impl Sized {}

    pub(crate) fn running_client() -> impl Sized {}

    pub(crate) const fn older_writer() -> bool {
        false
    }

    pub(crate) const fn stored() -> bool {
        false
    }

    pub(crate) const fn in_new_body() -> bool {
        false
    }

    pub(crate) const fn nested() -> bool {
        false
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct Reading;

    pub(crate) const fn reading() -> Reading {
        Reading
    }

    pub(crate) fn running_as(_r: Reading) -> impl Sized {}

    pub(crate) fn set_older_release(_on: bool) {}

    pub(crate) const fn older_release() -> bool {
        false
    }

    pub(crate) fn this_release() -> impl Sized {}
}

pub(crate) use imp::active;
/// Dynamic SQL uses client name resolution, but a handler in an older stored body
/// can still depend on the SQLSTATE and message that its EXECUTE raised.
pub(crate) use imp::older_writer as legacy_diagnostics;
/// Whether a release before 9.2.0 wrote the text running on this thread: a
/// statement its log holds, a routine it stored, or what such a routine hands
/// to EXECUTE, at any depth. A routine created there is stored as that
/// release's, and runs the same however often it is created again.
pub(crate) use imp::older_writer;
/// Run `run`, a statement the log holds as the printer wrote it from a
/// syntax tree, whatever the session's spelling: text parsed as a
/// statement is read as PostgreSQL spells it (no backslash escapes, `"…"`
/// an identifier), while the session stays as it is for everything else
/// the statement does, a stored view body read for its columns included.
pub use imp::reading_printed;
/// Run `run`, a statement the log replays, with the refusals a newer
/// build added at analysis left out.
pub use imp::replaying_committed;

/// `d`, the session's dialect, for the text of the statement running on
/// this thread: the printer's spelling while [`reading_printed`] runs one.
pub(crate) fn as_printed(d: spg_sql::lexer::Dialect) -> spg_sql::lexer::Dialect {
    if imp::printed() {
        spg_sql::lexer::Dialect {
            backslash_escapes: false,
            double_quoted_identifiers: true,
            ..d
        }
    } else {
        d
    }
}
/// While the value `this_release` answers lives, what runs is read as this release reads it, in
/// a statement an older one logged too: an index key, which every later lookup computes so.
pub(crate) use imp::this_release;
/// How the text running on this thread is read (`reading`), for a part of
/// it deferred to run later, which runs read the same way while the value
/// `running_as` answers lives: a writing statement a cursor was opened for
/// runs at the first FETCH.
pub(crate) use imp::{Reading, reading, running_as};
/// While the value `running_stored(older)` answers lives, a view's or a
/// routine's stored body runs on this thread: with `older`, one a release
/// before 9.2.0 stored, whose collation names resolve as that release
/// resolved them (`stored`); without, one this release stored, whose names
/// resolve as a client's do, the ones its expressions evaluate included
/// (`in_new_body`). While the value `running_client` answers lives, a
/// statement EXECUTE runs is read as a client's. `nested` says either runs:
/// a position in their text is not one in the client's statement.
pub(crate) use imp::{in_new_body, nested, running_client, running_stored, stored};
/// Whether the statement running on this thread is one a release before
/// this one logged: a call resolves as that release resolved it, and what
/// that release left to the row that reached it is not judged before one.
pub(crate) use imp::{older_release, set_older_release};
