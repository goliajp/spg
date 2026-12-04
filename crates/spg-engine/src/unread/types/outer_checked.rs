//! A statement run with values substituted in: a correlated subquery or a
//! LATERAL query once per outer row, a prepared statement at EXECUTE. Its
//! analysis was done before any value was substituted, the outer row's
//! columns and the parameters each of its declared type; analysing it again
//! per row cost a third of such a query's time, and read a substituted value
//! as an untyped constant written in the query. A function body it calls is
//! a statement of its own, analysed as any other.

#[cfg(feature = "std")]
mod imp {
    extern crate std;

    use core::cell::Cell;

    std::thread_local! {
        static SUBSTITUTED: Cell<bool> = const { Cell::new(false) };
    }

    fn with<R>(on: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                SUBSTITUTED.with(|c| c.set(self.0));
            }
        }
        let _restore = Restore(SUBSTITUTED.with(|c| c.replace(on)));
        run()
    }

    /// `run` with values substituted in, [`active`] inside it.
    pub fn run<R>(run: impl FnOnce() -> R) -> R {
        with(true, run)
    }

    /// `run`, a routine body, analysed as any statement is.
    pub fn own<R>(run: impl FnOnce() -> R) -> R {
        with(false, run)
    }

    /// Whether the statement being analysed had values substituted in.
    pub fn active() -> bool {
        SUBSTITUTED.with(Cell::get)
    }
}

#[cfg(not(feature = "std"))]
mod imp {
    pub fn run<R>(run: impl FnOnce() -> R) -> R {
        run()
    }

    pub fn own<R>(run: impl FnOnce() -> R) -> R {
        run()
    }

    pub const fn active() -> bool {
        false
    }
}

pub(crate) use imp::{active, own, run};

impl crate::Engine {
    /// Run `s`, a correlated subquery with an outer row's values substituted
    /// in, without analysing it again.
    pub(crate) fn exec_substituted(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: crate::CancelToken<'_>,
    ) -> Result<crate::QueryResult, crate::EngineError> {
        run(|| self.exec_select_cancel(s, cancel))
    }
}
