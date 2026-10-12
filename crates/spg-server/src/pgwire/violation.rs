//! The table a constraint violation is reported on, carried from where the
//! engine's error becomes wire text to where it is sent. The extended
//! protocol passes only the text between the two, and a connection runs
//! on one thread, so the table rides beside it.

use std::cell::RefCell;

use spg_engine::EngineError;

thread_local! {
    static TABLE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Remember the table `e` is reported on, or that it names none.
pub(super) fn note(e: &EngineError) {
    TABLE.with(|t| *t.borrow_mut() = table_of(e).map(String::from));
}

/// The table the error being sent is reported on, forgotten once read.
pub(super) fn take() -> Option<String> {
    TABLE.with(|t| t.borrow_mut().take())
}

fn table_of(e: &EngineError) -> Option<&str> {
    match e {
        EngineError::OnTable { table, .. } => Some(table),
        EngineError::At { inner, .. } | EngineError::Located { inner, .. } => table_of(inner),
        _ => None,
    }
}
