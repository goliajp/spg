//! Which session the calling thread is acting for.
//!
//! One [`Engine`](crate::Engine) serves every connection of a server, and
//! until 9.2.0 it held ONE installed session: a connection installed its
//! own under the write lock, released the lock, and executed under a later
//! acquisition — by which time another connection could have installed
//! theirs. Statements then ran in another connection's session (its
//! `search_path`, its time zone, its temporary tables), and a reader under
//! the shared read lock could not install anything at all. Measured on the
//! published 9.1.0: of 1,922 concurrent autocommit INSERTs from two groups
//! of clients with different search paths, 1,301 landed in the other
//! group's schema.
//!
//! The session now belongs to the THREAD executing for it. Every session's
//! state stays in the engine's table; the thread records which entry it
//! acts for, and every access to session state goes through that entry.
//! A connection's statements all run on the connection's thread, so
//! installing once is enough until the thread acts for someone else (the
//! commit queue's leader does, one task at a time).
//!
//! `no_std` has no threads to tell apart: the slot is a single global.

#[cfg(feature = "std")]
extern crate std;

/// The thread's session: its id and its entry in the engine's table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ThreadSession {
    pub(crate) id: u32,
    pub(crate) slot: usize,
}

impl ThreadSession {
    /// The embedded / default session every engine starts with.
    pub(crate) const DEFAULT: Self = Self { id: 0, slot: 0 };
}

#[cfg(feature = "std")]
std::thread_local! {
    static CURRENT: core::cell::Cell<ThreadSession> =
        const { core::cell::Cell::new(ThreadSession::DEFAULT) };
}

#[cfg(not(feature = "std"))]
static CURRENT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub(crate) fn current() -> ThreadSession {
    #[cfg(feature = "std")]
    {
        CURRENT.with(core::cell::Cell::get)
    }
    #[cfg(not(feature = "std"))]
    {
        let packed = CURRENT.load(core::sync::atomic::Ordering::Relaxed);
        #[allow(clippy::cast_possible_truncation)]
        ThreadSession {
            id: (packed >> 32) as u32,
            slot: (packed & 0xFFFF_FFFF) as usize,
        }
    }
}

pub(crate) fn set_current(s: ThreadSession) {
    #[cfg(feature = "std")]
    CURRENT.with(|c| c.set(s));
    #[cfg(not(feature = "std"))]
    CURRENT.store(
        (u64::from(s.id) << 32) | (s.slot as u64 & 0xFFFF_FFFF),
        core::sync::atomic::Ordering::Relaxed,
    );
}

/// Run `f` over `n` shards on the host's parallel runner, each shard on
/// whatever worker thread the runner picks but acting for the CALLER's
/// session: the same session entry, and the same name context for
/// catalog lookups. A worker thread otherwise carries whatever session it
/// last ran for, or none.
pub(crate) fn run_shards(
    runner: &dyn crate::ParallelRunner,
    n: usize,
    f: &(dyn Fn(usize) -> alloc::boxed::Box<dyn core::any::Any + Send> + Sync),
) -> alloc::vec::Vec<alloc::boxed::Box<dyn core::any::Any + Send>> {
    let caller = current();
    #[cfg(feature = "std")]
    let names = spg_storage::name_context::thread_context();
    runner.run_shards(n, &|i| {
        set_current(caller);
        #[cfg(feature = "std")]
        spg_storage::name_context::install_for_thread(names.clone());
        f(i)
    })
}
