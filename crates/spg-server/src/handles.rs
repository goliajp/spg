//! 9.2.0 — the engine handle a statement runs on.
//!
//! The server's root engine owns nothing a statement reads: it detached its
//! committed database at boot (`Engine::detach_world`) and only makes
//! handles (`Engine::connect`). Each connection thread keeps one handle for
//! its life ([`install`] / [`uninstall`]) — its session, its transaction,
//! its statement state. Anything else that reaches the engine (a background
//! worker, authentication before the connection has a handle) gets a handle
//! of its own for the call.
//!
//! [`write`] and [`read`] replace what used to be the one engine lock:
//! `write` holds the committed database alone, `read` shares it with other
//! readers. The guard owns the handle for its life — taken out of the
//! thread's slot and put back when it drops — so nothing borrows the slot
//! while the engine runs.

use std::cell::RefCell;

use spg_engine::{Engine, SectionToken};

use crate::ServerState;

thread_local! {
    // boxed: a statement takes the handle out and puts it back, a move each way
    static CONN_ENGINE: RefCell<Option<Box<Engine>>> = const { RefCell::new(None) };
}

/// Give this thread (a connection's, or a long-lived worker's) its handle.
pub(crate) fn install(engine: Engine) {
    put_back(Box::new(engine));
}

fn put_back(engine: Box<Engine>) {
    CONN_ENGINE.with(|c| *c.borrow_mut() = Some(engine));
}

/// Take this thread's handle back, at the end of its connection.
pub(crate) fn uninstall() -> Option<Engine> {
    CONN_ENGINE.with(|c| c.borrow_mut().take()).map(|e| *e)
}

/// A handle made for one call, from the root.
pub(crate) fn temporary(state: &ServerState) -> Engine {
    state
        .root
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .connect()
}

/// The engine inside a section; see the module docs.
pub(crate) struct EngineUse {
    engine: Option<Box<Engine>>,
    token: Option<SectionToken>,
    /// Came from the thread's slot, and goes back there.
    installed: bool,
}

impl std::ops::Deref for EngineUse {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        self.engine
            .as_ref()
            .expect("an EngineUse holds its engine until it drops")
    }
}

impl std::ops::DerefMut for EngineUse {
    fn deref_mut(&mut self) -> &mut Engine {
        self.engine
            .as_mut()
            .expect("an EngineUse holds its engine until it drops")
    }
}

impl Drop for EngineUse {
    fn drop(&mut self) {
        let Some(mut engine) = self.engine.take() else {
            return;
        };
        if let Some(token) = self.token.take() {
            engine.end_section(token);
        }
        if self.installed {
            put_back(engine);
        }
        crate::lock_wake::section_ended();
    }
}

/// Never returned: the section cannot be poisoned. The `Result` keeps the
/// shape the engine's `RwLock` guards had at every call site.
#[derive(Debug)]
pub(crate) struct Unavailable;

fn take_handle(state: &ServerState) -> (Box<Engine>, bool) {
    match CONN_ENGINE.with(|c| c.borrow_mut().take()) {
        Some(engine) => (engine, true),
        None => (Box::new(temporary(state)), false),
    }
}

/// Hold the committed database alone.
pub(crate) fn write(state: &ServerState) -> Result<EngineUse, Unavailable> {
    let (mut engine, installed) = take_handle(state);
    crate::conn_waits(1);
    let token = engine.begin_write();
    crate::conn_waits(0);
    crate::lock_wake::section_begins();
    Ok(EngineUse {
        engine: Some(engine),
        token: Some(token),
        installed,
    })
}

/// How long a background maintenance tick waits for a moment the database
/// is free before it skips to its next tick.
const MAINTENANCE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(1);

/// Hold the committed database alone for background maintenance, or
/// `None` when it stayed busy for `MAINTENANCE_PATIENCE`. Unlike
/// [`write`], the wait does not hold back new statements: a tick queued
/// behind a long read used to stop every new statement on the server,
/// `pg_cancel_backend` included, until that read ended.
pub(crate) fn write_for_maintenance(state: &ServerState) -> Option<EngineUse> {
    let (mut engine, installed) = take_handle(state);
    let Some(token) = engine.begin_write_when_idle(MAINTENANCE_PATIENCE) else {
        if installed {
            put_back(engine);
        }
        return None;
    };
    crate::lock_wake::section_begins();
    Some(EngineUse {
        engine: Some(engine),
        token: Some(token),
        installed,
    })
}

/// The section a connection's end runs in: alone when it has a transaction
/// to take back or temporary relations to drop, else next to readers. Had
/// every end waited as a writer, a client leaving during a long read would
/// hold back every new statement until that read ended.
pub(crate) fn for_session_end(
    state: &ServerState,
    tx: spg_engine::TxId,
    session: u32,
) -> Result<EngineUse, Unavailable> {
    let alone = {
        let e = local(state)?;
        e.is_tx_open(tx) || e.session_owns_temp_relations(session)
    };
    if alone { write(state) } else { read(state) }
}

/// 9.2.0 (N3) — write rows of `tables` (catalog keys) next to readers and
/// to writers of other tables; see `Engine::enter_rows`.
pub(crate) fn rows(state: &ServerState, tables: Vec<String>) -> Result<EngineUse, Unavailable> {
    let (mut engine, installed) = take_handle(state);
    crate::conn_waits(1);
    let token = engine.begin_rows(tables);
    crate::conn_waits(0);
    crate::lock_wake::section_begins();
    Ok(EngineUse {
        engine: Some(engine),
        token: Some(token),
        installed,
    })
}

/// 9.2.0 — the section a statement runs in: first next to readers, then
/// wherever the engine sends it back to.
#[derive(Debug, Clone)]
pub(crate) enum Section {
    Read,
    /// (N4) Rows of these tables (catalog keys), next to readers.
    Rows(Vec<String>),
    Write,
}

impl Section {
    /// `Write` when `alone`, else `Read`.
    pub(crate) const fn first(alone: bool) -> Self {
        if alone { Self::Write } else { Self::Read }
    }

    pub(crate) fn enter(&self, state: &ServerState) -> Result<EngineUse, Unavailable> {
        match self {
            Self::Read => read(state),
            Self::Rows(tables) => rows(state, tables.clone()),
            Self::Write => write(state),
        }
    }

    /// Where the statement that answered `r` runs again, if the engine
    /// sent it back before it did anything.
    pub(crate) fn retry<T>(r: &Result<T, spg_engine::EngineError>) -> Option<Self> {
        match r {
            Err(spg_engine::EngineError::NeedsWriteSection) => Some(Self::Write),
            Err(spg_engine::EngineError::NeedsRowSection(tables)) => {
                Some(Self::Rows(tables.clone()))
            }
            _ => None,
        }
    }
}

/// Read the committed database next to other readers.
pub(crate) fn read(state: &ServerState) -> Result<EngineUse, Unavailable> {
    let (mut engine, installed) = take_handle(state);
    crate::conn_waits(1);
    let token = engine.begin_read();
    crate::conn_waits(0);
    crate::lock_wake::section_begins();
    Ok(EngineUse {
        engine: Some(engine),
        token: Some(token),
        installed,
    })
}

/// This thread's handle for as long as the value lives: a connection's
/// (its guard holds one, dropped after the guard has ended the session),
/// or a long-lived worker's whose sessions must outlast one call.
pub(crate) struct ThreadHandle(());

impl Drop for ThreadHandle {
    fn drop(&mut self) {
        uninstall();
    }
}

/// Give this thread a handle of its own until the returned value drops.
pub(crate) fn for_this_thread(state: &ServerState) -> ThreadHandle {
    install(temporary(state));
    ThreadHandle(())
}

/// [`for_this_thread`] for a client connection, whose session is read-only
/// on a follower: only the primary's log may write there.
pub(crate) fn for_client_thread(state: &ServerState) -> ThreadHandle {
    let mut engine = temporary(state);
    engine.set_in_recovery(is_follower(state));
    install(engine);
    ThreadHandle(())
}

/// Whether this server follows a primary: `SPG_FOLLOW_OF` with both files,
/// the condition the follower thread starts on.
pub(crate) fn is_follower(state: &ServerState) -> bool {
    static FOLLOWER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOLLOWER.get_or_init(|| {
        std::env::var("SPG_FOLLOW_OF").is_ok_and(|v| !v.is_empty())
            && state.db_path.is_some()
            && state.wal_path.is_some()
    })
}

/// The log this server's own statements go into. A follower has none: its
/// log is its primary's, and nothing a client does there belongs in it.
pub(crate) fn own_log(state: &ServerState) -> Option<&std::sync::Mutex<crate::wal_file::WalFile>> {
    state.wal.as_ref().filter(|_| !is_follower(state))
}

/// The `in_hot_standby` a PostgreSQL client is told at startup.
pub(crate) fn standby(state: &ServerState) -> &'static str {
    if is_follower(state) { "on" } else { "off" }
}

/// [`for_this_thread`], the handle taking over the root's sessions and open
/// transactions: a follower's replay goes on from where recovery stopped.
pub(crate) fn inheriting_root_for_this_thread(state: &ServerState) -> ThreadHandle {
    let handle = state
        .root
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .connect_inheriting();
    install(handle);
    ThreadHandle(())
}

/// The handle without entering a section, for what touches only the
/// connection's own session and transaction slot or the shared state
/// (its notices, its time zone, whether its slot is open, the
/// notifications routed to it). Reaching the committed database from
/// here is a panic, never a read of something stale: the handle holds
/// none of it.
pub(crate) fn local(state: &ServerState) -> Result<EngineUse, Unavailable> {
    let (engine, installed) = take_handle(state);
    Ok(EngineUse {
        engine: Some(engine),
        token: None,
        installed,
    })
}

/// 9.2.0 — a native-protocol connection proved to be `user`: the engine
/// judges it as that account (its grants, row policies and attributes),
/// not as the superuser it was judged as before.
pub(crate) fn install_identity(state: &ServerState, pid: u32, user: &str) {
    if let Ok(mut e) = local(state) {
        e.set_current_session(pid);
        e.set_session_user(user);
        e.set_session_authenticated();
    }
}

/// [`install_endpoints`] of a client of the PostgreSQL protocol, which it
/// stays whatever dialect its session then speaks.
pub(crate) fn install_postgresql_client(state: &ServerState, conn: &crate::ConnState) {
    install_endpoints(state, conn);
    if let Ok(mut e) = local(state) {
        e.set_postgresql_client();
    }
}

/// The connection's two ends, for `inet_client_addr()` and its siblings.
pub(crate) fn install_endpoints(state: &ServerState, conn: &crate::ConnState) {
    if let Ok(mut e) = local(state) {
        let end = |a: std::net::SocketAddr| (a.ip().to_string(), a.port());
        e.set_current_session(conn.pid);
        e.set_connection_endpoints(
            conn.client_addr.map(end),
            conn.sock
                .as_ref()
                .and_then(|s| s.local_addr().ok())
                .map(end),
        );
    }
}
