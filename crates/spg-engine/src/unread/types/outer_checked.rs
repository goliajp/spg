//! A correlated subquery runs once per outer row, with that row's values
//! substituted in, as a statement of its own. The statement around it
//! already analysed its nested queries, before any value was substituted;
//! analysing them again for every row cost a third of such a query's time,
//! and read a substituted NULL as one written in the query.

#[cfg(feature = "std")]
mod imp {
    extern crate std;

    use core::cell::Cell;

    std::thread_local! {
        static CHECKED: Cell<bool> = const { Cell::new(false) };
    }

    struct Restore(bool);

    impl Drop for Restore {
        fn drop(&mut self) {
            CHECKED.with(|c| c.set(self.0));
        }
    }

    pub fn run<R>(run: impl FnOnce() -> R) -> R {
        let _restore = Restore(CHECKED.with(|c| c.replace(true)));
        run()
    }

    /// Whether the statement about to be analysed is such a subquery; the
    /// answer is given once, so a function its rows call analyses its own.
    pub fn take() -> bool {
        CHECKED.with(|c| c.replace(false))
    }
}

#[cfg(not(feature = "std"))]
mod imp {
    pub fn run<R>(run: impl FnOnce() -> R) -> R {
        run()
    }

    pub const fn take() -> bool {
        false
    }
}

pub(crate) use imp::{run, take};

impl crate::Engine {
    /// Run `s`, a correlated subquery with an outer row's values substituted
    /// in, without analysing its nested queries again.
    pub(crate) fn exec_substituted(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: crate::CancelToken<'_>,
    ) -> Result<crate::QueryResult, crate::EngineError> {
        run(|| self.exec_select_cancel(s, cancel))
    }
}
