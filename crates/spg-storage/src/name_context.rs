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
    /// The schemas of that path written before a `pg_catalog` it lists:
    /// their functions come before the built-ins.
    pub before_catalog: Vec<String>,
    /// Where `pg_temp` is written on that path: after this many of its
    /// schemas. `None` when it is not written, or `pg_catalog` comes
    /// before it: a CREATE then never lands in the temporary namespace by
    /// the path.
    pub temp_slot: Option<usize>,
    /// The path lists `pg_temp` after `pg_catalog`, explicit or implicit:
    /// a temporary relation's row type then comes after the built-in type
    /// of its name, which it otherwise shadows.
    pub temp_types_after_catalog: bool,
    /// The mangled prefix of this session's temporary relations, or
    /// `None` when the session has none (one `Option` check per lookup).
    pub temp_prefix: Option<String>,
    /// The database this session is connected to, when `CREATE DATABASE`
    /// made it; `None` is the datadir's own.
    pub database: Option<String>,
    /// MySQL's `lower_case_table_names = 1`: names compare without case.
    pub case_insensitive_names: bool,
    /// A MySQL session, whose `db.t` names database `db`: a key that
    /// carries a database keeps it rather than taking the session's.
    pub keys_name_their_database: bool,
    /// Statements a release before 9.2.0 logged are being replayed: a bare
    /// keyword type name (`numeric`) reaches a user type of that name on
    /// the path, and a table's frozen rows are looked for by its name, as
    /// they were when they ran.
    pub older_type_names: bool,
}

impl NameContext {
    /// A session that never set anything: `public`, no temporary
    /// namespace, the datadir's own database, exact case.
    #[must_use]
    pub fn new() -> Self {
        Self {
            search_path: alloc::vec![String::from(spg_sql::namespace::PUBLIC)],
            before_catalog: Vec::new(),
            temp_slot: None,
            temp_types_after_catalog: false,
            temp_prefix: None,
            database: None,
            case_insensitive_names: false,
            keys_name_their_database: false,
            older_type_names: false,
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

#[cfg(feature = "std")]
std::thread_local! {
    /// A search path that overrides every context's on this thread, and
    /// [`NameContext::temp_types_after_catalog`] when it sets that too.
    static PATH_OVERRIDE: core::cell::RefCell<Option<PathOverride>> =
        const { core::cell::RefCell::new(None) };
}

/// Run `f` with name lookups on this thread searching `path` in place of
/// the session's search path, the context's other answers kept.
#[cfg(feature = "std")]
pub fn with_search_path<R>(path: Vec<String>, f: impl FnOnce() -> R) -> R {
    with_search_path_at(path, (None, None, Vec::new()), f)
}

/// Whether a routine's or a maintenance operation's search path overrides
/// the session's on this thread.
#[must_use]
pub fn path_overridden() -> bool {
    #[cfg(feature = "std")]
    return PATH_OVERRIDE.with(|p| p.borrow().is_some());
    #[cfg(not(feature = "std"))]
    false
}

#[cfg(feature = "std")]
type PathOverride = (Vec<String>, Option<usize>, Option<bool>, Vec<String>);

/// [`with_search_path`], `pg_temp` written after `temp_slot` of its
/// schemas (see [`NameContext::temp_slot`]), with `temp_after` the
/// answer of [`NameContext::temp_types_after_catalog`] for that path, and
/// `before` its [`NameContext::before_catalog`].
#[cfg(feature = "std")]
pub fn with_search_path_at<R>(
    path: Vec<String>,
    (temp_slot, temp_after, before): (Option<usize>, Option<bool>, Vec<String>),
    f: impl FnOnce() -> R,
) -> R {
    struct Restore(Option<PathOverride>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PATH_OVERRIDE.with(|p| *p.borrow_mut() = self.0.take());
        }
    }
    let over = (path, temp_slot, temp_after, before);
    let _restore = Restore(PATH_OVERRIDE.with(|p| p.borrow_mut().replace(over)));
    f()
}

pub(crate) fn effective(own: &NameContext) -> Names<'_> {
    #[cfg(feature = "std")]
    if let Some(ctx) = thread_context() {
        return Names::Thread(ctx);
    }
    Names::Own(own)
}

impl crate::Catalog {
    /// 9.0.0 (C8) — install the database this session is connected to.
    /// `None` is the datadir's own. Same shape as
    /// [`Catalog::set_search_path`].
    pub fn set_database(&mut self, database: Option<String>) {
        self.own_names().database = database;
    }

    /// The database this catalog's OWN context names — not the calling
    /// thread's, which a lookup prefers; see this module.
    #[must_use]
    #[deprecated(
        since = "9.2.0",
        note = "a server thread's own context overrides it; use `effective_database`"
    )]
    pub fn database(&self) -> Option<&str> {
        self.names.database.as_deref()
    }

    /// 9.2.0 — the database a lookup made now would use: the calling
    /// thread's context when it installed one, this catalog's otherwise.
    #[must_use]
    pub fn effective_database(&self) -> Option<String> {
        self.names().database.clone()
    }

    /// 9.0.0 (C9) — install the calling session's `search_path`. Same
    /// shape as [`Catalog::set_temp_prefix`] and for the same reason: one
    /// catalog serves every connection, so a per-session answer has to be
    /// re-installed on each switch. An empty path reaches no schema.
    pub fn set_search_path(&mut self, path: Vec<String>) {
        self.own_names().search_path = path;
    }

    /// The search path this catalog's OWN context holds — not the calling
    /// thread's, which a lookup prefers; see this module.
    #[must_use]
    #[deprecated(
        since = "9.2.0",
        note = "a server thread's own context overrides it; use `effective_search_path`"
    )]
    pub fn search_path(&self) -> &[String] {
        &self.names.search_path
    }

    /// 9.2.0 — the schemas a lookup made now would search, in order: the
    /// calling thread's context when it installed one, this catalog's
    /// otherwise.
    #[must_use]
    pub fn effective_search_path(&self) -> Vec<String> {
        self.names().search_path.clone()
    }

    /// 9.2.0 — where `pg_temp` is written on the search path a lookup made
    /// now would use; see [`NameContext::temp_slot`].
    #[must_use]
    pub fn effective_temp_slot(&self) -> Option<usize> {
        self.names().temp_slot
    }

    /// 9.2.0 — see [`NameContext::temp_types_after_catalog`].
    #[must_use]
    pub fn temp_types_after_catalog(&self) -> bool {
        self.names().temp_types_after_catalog
    }

    /// 9.2.0 — install a single-session host's whole name context; see
    /// [`Catalog::set_search_path`].
    pub fn set_name_context(&mut self, names: NameContext) {
        self.names = Arc::new(names);
    }

    /// This catalog's own context, to change it in no clone.
    pub(crate) fn own_names(&mut self) -> &mut NameContext {
        Arc::make_mut(&mut self.names)
    }

    /// The name context lookups use right now; see this module.
    pub(crate) fn names(&self) -> Names<'_> {
        let names = if self.follows_thread_names {
            effective(&self.names)
        } else {
            Names::Own(&self.names)
        };
        #[cfg(feature = "std")]
        if let Some((path, temp_slot, temp_after, before)) =
            PATH_OVERRIDE.with(|p| p.borrow().clone())
        {
            let mut ctx = (*names).clone();
            ctx.search_path = path;
            ctx.temp_slot = temp_slot;
            if let Some(after) = temp_after {
                ctx.temp_types_after_catalog = after;
            }
            ctx.before_catalog = before;
            return Names::Thread(Arc::new(ctx));
        }
        names
    }

    /// The table filed under `key`, for its frozen rows. A release before
    /// 9.2.0 looked the key up as a name, so a table in front of it hid
    /// them from the statements it logged.
    pub(crate) fn cold_table(&self, key: &str) -> Option<&crate::Table> {
        if self.names().older_type_names {
            return self.get(key);
        }
        self.get_by_key(key)
    }

    pub(crate) fn cold_table_mut(&mut self, key: &str) -> Option<&mut crate::Table> {
        if self.names().older_type_names {
            return self.get_mut(key);
        }
        self.get_by_key_mut(key)
    }

    /// Whether the bare type name `written` is one the grammar reads as
    /// the built-in (`numeric`, `interval`), so no user type of its name
    /// is looked up; never while replaying a release before 9.2.0.
    #[must_use]
    pub fn keyword_type_is_built_in(&self, written: &str) -> bool {
        spg_sql::keywords::is_keyword_type(written) && !self.names().older_type_names
    }

    /// The schemas whose functions come before the built-ins.
    #[must_use]
    pub fn schemas_before_catalog(&self) -> Vec<String> {
        self.names().before_catalog.clone()
    }

    /// 9.2.0 — make lookups on this catalog (and on every clone made from
    /// it afterwards) prefer the calling thread's name context; see
    /// [`name_context`]. For the catalog a multi-session host shares.
    pub fn follow_thread_names(&mut self, on: bool) {
        self.follows_thread_names = on;
    }
}
