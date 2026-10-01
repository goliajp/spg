//! What an unqualified relation name resolves against: the search path,
//! the temporary namespace, the database and the case rule.
//!
//! These four answers belong to a CONNECTION, while one [`Catalog`] serves
//! every connection of a server — and the transactions' shadow catalogs
//! are clones of it. Until 9.2.0 the engine installed them into the catalog
//! on each session switch, so the answer was whatever the last connection
//! to switch had installed: a statement ran in another connection's schema
//! whenever a switch landed between its own switch and its execution, and
//! a reader under the shared read lock could not switch at all.
//!
//! A server thread now installs its connection's context for itself
//! ([`install_for_thread`]); every resolution reads the thread's context
//! and falls back to the catalog's own only when the thread has none. The
//! catalog's own is what a single-session host uses, and all a `no_std`
//! build has.
//!
//! [`Catalog`]: crate::Catalog

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The four answers a name lookup needs from its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameContext {
    /// The schemas an unqualified relation name is looked for in, in
    /// order: `public` for a session that set none, nothing at all after
    /// `SET search_path = ''`.
    pub search_path: Vec<String>,
    /// The mangled prefix of this session's temporary relations, or
    /// `None` when the session has none (one `Option` check per lookup).
    pub temp_prefix: Option<String>,
    /// The database this session is connected to, when `CREATE DATABASE`
    /// made it; `None` is the datadir's own.
    pub database: Option<String>,
    /// MySQL's `lower_case_table_names = 1`: names compare without case.
    pub case_insensitive_names: bool,
}

impl NameContext {
    /// A session that never set anything: `public`, no temporary
    /// namespace, the datadir's own database, exact case.
    #[must_use]
    pub fn new() -> Self {
        Self {
            search_path: alloc::vec![String::from(spg_sql::namespace::PUBLIC)],
            temp_prefix: None,
            database: None,
            case_insensitive_names: false,
        }
    }
}

impl Default for NameContext {
    fn default() -> Self {
        Self::new()
    }
}

/// The context a lookup uses: the calling thread's when it installed one,
/// the catalog's own otherwise.
pub(crate) enum Names<'a> {
    Own(&'a NameContext),
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    Thread(Arc<NameContext>),
}

impl core::ops::Deref for Names<'_> {
    type Target = NameContext;
    fn deref(&self) -> &NameContext {
        match self {
            Names::Own(c) => c,
            Names::Thread(c) => c,
        }
    }
}

#[cfg(feature = "std")]
std::thread_local! {
    static THREAD_NAMES: core::cell::RefCell<Option<Arc<NameContext>>> =
        const { core::cell::RefCell::new(None) };
}

/// Install `ctx` as the calling thread's name context; `None` removes it,
/// after which lookups on this thread use each catalog's own context.
///
/// A connection's thread calls this whenever it starts acting for a
/// session, and again whenever that session changes one of the four
/// answers.
#[cfg(feature = "std")]
pub fn install_for_thread(ctx: Option<Arc<NameContext>>) {
    THREAD_NAMES.with(|t| *t.borrow_mut() = ctx);
}

/// The calling thread's installed context, if any.
#[cfg(feature = "std")]
#[must_use]
pub fn thread_context() -> Option<Arc<NameContext>> {
    THREAD_NAMES.with(|t| t.borrow().clone())
}

pub(crate) fn effective(own: &NameContext) -> Names<'_> {
    #[cfg(feature = "std")]
    if let Some(ctx) = thread_context() {
        return Names::Thread(ctx);
    }
    Names::Own(own)
}
