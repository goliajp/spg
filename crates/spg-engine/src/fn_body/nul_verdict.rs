//! Whether a routine body decodes a NUL, asked on every call (a row
//! trigger's, on every row): lexing the body each time costs as much as
//! parsing it again, so each thread keeps the answer by the body's text.

#[cfg(feature = "std")]
extern crate std;

use spg_sql::lexer::LexError;

#[cfg(feature = "std")]
std::thread_local! {
    static SEEN: core::cell::RefCell<std::collections::HashMap<alloc::string::String, Option<LexError>>> =
        core::cell::RefCell::new(std::collections::HashMap::new());
}

/// The bodies a session calls are few; past this many the map starts over.
#[cfg(feature = "std")]
const KEPT: usize = 256;

#[cfg(feature = "std")]
pub(super) fn nul_escape(body: &str) -> Option<LexError> {
    if let Some(seen) = SEEN.with(|s| s.borrow().get(body).cloned()) {
        return seen;
    }
    let verdict = super::nul_escape(body);
    SEEN.with(|s| {
        let mut s = s.borrow_mut();
        if s.len() >= KEPT {
            s.clear();
        }
        s.insert(alloc::string::String::from(body), verdict.clone());
    });
    verdict
}

#[cfg(not(feature = "std"))]
pub(super) fn nul_escape(body: &str) -> Option<LexError> {
    super::nul_escape(body)
}
