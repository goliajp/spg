//! 9.2.0 — one engine handle per connection.
//!
//! An engine built with [`Engine::new`] (or restored) owns its committed
//! database and is all an embedded host needs. A server makes it the root:
//! [`Engine::detach_world`] puts the committed database where every handle
//! can reach it, and [`Engine::connect`] gives each connection a handle of
//! its own — its sessions, its transaction, its statement state — over the
//! same shared state. A handle enters a [`Section`] to run anything that
//! reads or writes the committed database: [`Engine::enter_write`] alone,
//! [`Engine::enter_read`] next to other readers.

extern crate std;

use crate::Engine;
use crate::world::WorldRef;

/// A handle inside a section; dereferences to the engine and leaves the
/// section when dropped (panics included).
pub struct Section<'a> {
    engine: &'a mut Engine,
    token: Option<SectionToken>,
}

/// 9.2.0 — proof of a section entered with [`Engine::begin_write`] or
/// [`Engine::begin_read`], to hand back to [`Engine::end_section`]. For a
/// host that owns its handle by value and cannot keep a [`Section`]
/// borrowing it; everyone else uses `enter_write` / `enter_read`.
#[must_use = "a section is left only by handing its token to end_section"]
#[derive(Debug)]
pub struct SectionToken {
    held: Held,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Held {
    /// The handle owns its world outright: nothing to take or give back.
    Nothing,
    Read,
    Write,
    /// 9.2.0 (N3) — a row section; see [`Engine::enter_rows`].
    Rows,
    /// A row section that found no one else in, and holds the world alone.
    RowsAlone,
}

impl core::fmt::Debug for Section<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Section")
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}

impl core::ops::Deref for Section<'_> {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        self.engine
    }
}

impl core::ops::DerefMut for Section<'_> {
    fn deref_mut(&mut self) -> &mut Engine {
        self.engine
    }
}

impl Drop for Section<'_> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            self.engine.end_section(token);
        }
    }
}

impl Engine {
    /// Put this engine's committed database where every handle made by
    /// [`Self::connect`] reaches it. From here on the engine itself is a
    /// handle too and runs statements inside sections.
    pub fn detach_world(&mut self) {
        // recovery changed its sessions in no section, and other handles
        // may read them before this one leaves its first
        self.publish_session_images();
        match core::mem::replace(&mut self.world, WorldRef::Detached) {
            WorldRef::Owned(world) => self.shared.world.install(world),
            other => self.world = other,
        }
    }

    /// A handle for another connection: the same committed database and
    /// shared state, sessions and a transaction of its own, this engine's
    /// configuration. Detach the world first ([`Self::detach_world`]).
    #[must_use]
    pub fn connect(&self) -> Engine {
        Engine {
            shared: self.shared.clone(),
            world: WorldRef::Detached,
            parallel_runner: self.parallel_runner.clone(),
            mvcc_inplace: self.mvcc_inplace,
            autovacuum: self.autovacuum,
            autovacuum_inline: self.autovacuum_inline,
            plan_cache_max: self.plan_cache_max,
            clock: self.clock,
            salt_fn: self.salt_fn,
            max_query_rows: self.max_query_rows,
            max_query_bytes: self.max_query_bytes,
            temp_run_factory: self.temp_run_factory,
            activity_provider: self.activity_provider,
            audit_chain_provider: self.audit_chain_provider,
            audit_verifier: self.audit_verifier,
            slow_query_threshold_us: self.slow_query_threshold_us,
            slow_query_logger: self.slow_query_logger,
            backend_count_fn: self.backend_count_fn,
            tz_offset_fn: self.tz_offset_fn,
            tz_localize_fn: self.tz_localize_fn,
            tz_canon_fn: self.tz_canon_fn,
            tz_abbrev_fn: self.tz_abbrev_fn,
            tz_all_fn: self.tz_all_fn,
            env_cfg: self.env_cfg.clone(),
            #[cfg(feature = "injection-points")]
            injection_store: self.injection_store.clone(),
            redo_capture: self.redo_capture,
            ..Engine::default()
        }
    }

    /// [`Self::connect`], and the new handle takes over this one's sessions
    /// and open transactions — for the one worker that carries on what
    /// this engine was doing before it became the root (a follower goes on
    /// replaying from where recovery stopped, mid-transaction included).
    #[must_use]
    pub fn connect_inheriting(&mut self) -> Engine {
        let mut handle = self.connect();
        core::mem::swap(&mut handle.session0, &mut self.session0);
        core::mem::swap(&mut handle.sessions, &mut self.sessions);
        core::mem::swap(&mut handle.session_slots, &mut self.session_slots);
        core::mem::swap(&mut handle.tx_catalogs, &mut self.tx_catalogs);
        core::mem::swap(&mut handle.tx_writer_versions, &mut self.tx_writer_versions);
        core::mem::swap(&mut handle.tx_gucs, &mut self.tx_gucs);
        handle
    }

    /// Hold the committed database alone for what follows: a statement
    /// that writes it, a COMMIT, DDL, maintenance.
    pub fn enter_write(&mut self) -> Section<'_> {
        let token = self.begin_write();
        Section {
            engine: self,
            token: Some(token),
        }
    }

    /// Read the committed database next to other readers. Writing it
    /// inside this section is an internal error, never a lost write.
    pub fn enter_read(&mut self) -> Section<'_> {
        let token = self.begin_read();
        Section {
            engine: self,
            token: Some(token),
        }
    }

    /// 9.2.0 (N3) — write rows of `tables` (catalog keys) next to readers
    /// and to writers of other tables: the statement works on a copy of
    /// the committed database, and leaving the section puts the tables it
    /// wrote into the database everyone reads. The engine refuses, before
    /// it does anything, a statement that would write anything else
    /// ([`crate::EngineError::NeedsWriteSection`]).
    pub fn enter_rows(&mut self, tables: alloc::vec::Vec<alloc::string::String>) -> Section<'_> {
        let token = self.begin_rows(tables);
        Section {
            engine: self,
            token: Some(token),
        }
    }

    /// [`Self::enter_rows`] for a host that keeps no borrow: leave with
    /// [`Self::end_section`].
    pub fn begin_rows(
        &mut self,
        mut tables: alloc::vec::Vec<alloc::string::String>,
    ) -> SectionToken {
        if !matches!(self.world, WorldRef::Detached) {
            return SectionToken {
                held: Held::Nothing,
            };
        }
        tables.sort();
        tables.dedup();
        let held = match self.shared.world.rows(&tables) {
            crate::world::RowsGrant::Alone(world) => {
                self.world = WorldRef::Exclusive(world);
                self.alone_rows = Some(tables);
                Held::RowsAlone
            }
            crate::world::RowsGrant::Shared(base) => {
                self.world = WorldRef::Rows {
                    world: alloc::boxed::Box::new((*base).clone()),
                    base,
                    latched: tables,
                };
                Held::Rows
            }
        };
        self.install_thread_names();
        SectionToken { held }
    }

    /// [`Self::enter_write`] for a host that keeps no borrow: leave with
    /// [`Self::end_section`].
    pub fn begin_write(&mut self) -> SectionToken {
        if !matches!(self.world, WorldRef::Detached) {
            return SectionToken {
                held: Held::Nothing,
            };
        }
        let world = self.shared.world.write();
        self.world = WorldRef::Exclusive(world);
        // Name resolution reads the calling thread's copy of the session's
        // search path; another handle may have run on this thread since.
        self.install_thread_names();
        SectionToken { held: Held::Write }
    }

    /// [`Self::begin_write`] for background maintenance: enter only at a
    /// moment no one holds or awaits the database, waiting at most
    /// `patience` for one without keeping new statements out; `None` when
    /// none came.
    pub fn begin_write_when_idle(
        &mut self,
        patience: core::time::Duration,
    ) -> Option<SectionToken> {
        if !matches!(self.world, WorldRef::Detached) {
            return Some(SectionToken {
                held: Held::Nothing,
            });
        }
        let world = self.shared.world.write_when_idle(patience)?;
        self.world = WorldRef::Exclusive(world);
        self.install_thread_names();
        Some(SectionToken { held: Held::Write })
    }

    /// [`Self::enter_read`] for a host that keeps no borrow: leave with
    /// [`Self::end_section`].
    pub fn begin_read(&mut self) -> SectionToken {
        if !matches!(self.world, WorldRef::Detached) {
            return SectionToken {
                held: Held::Nothing,
            };
        }
        let world = self.shared.world.read();
        self.world = WorldRef::Shared(world);
        self.install_thread_names();
        SectionToken { held: Held::Read }
    }

    /// Leave the section `token` proves.
    pub fn end_section(&mut self, token: SectionToken) {
        if token.held != Held::Nothing {
            // a role changed in the section is the path's `$user` from here on
            self.path_follows_role();
            // Before the world is given back: whoever takes it next (a
            // backup, a follower's bootstrap) reads these images.
            self.publish_session_images();
        }
        if !matches!(token.held, Held::Nothing | Held::Read) {
            crate::prepared_stats::write_section_ended();
        }
        match token.held {
            Held::Nothing => {}
            Held::Write | Held::RowsAlone => {
                match core::mem::replace(&mut self.world, WorldRef::Detached) {
                    WorldRef::Exclusive(world) => {
                        self.alone_rows = None;
                        self.shared.world.end_write(world);
                        self.section_garbage.clear();
                    }
                    // Only a section changes a detached handle's world, so what
                    // it entered with is what it leaves with.
                    other => unreachable!("a write section left holding {other:?}"),
                }
            }
            Held::Read => {
                // Drop the shared world before the count goes down: the
                // next writer takes it as the only holder.
                self.world = WorldRef::Detached;
                self.shared.world.end_read();
            }
            Held::Rows => match core::mem::replace(&mut self.world, WorldRef::Detached) {
                WorldRef::Rows {
                    world,
                    base,
                    latched,
                } => self.shared.world.end_rows(&world, &base, &latched),
                other => unreachable!("a row section left holding {other:?}"),
            },
        }
        // 9.2.0 — a statement outside a transaction held its referenced
        // keys until its rows were published, which leaving did.
        if token.held != Held::Nothing {
            self.release_statement_fk_claims();
        }
        // After: a debug build's check may panic, and must not leave every
        // other connection waiting on the lock.
        #[cfg(debug_assertions)]
        if token.held != Held::Nothing {
            self.check_published_session_images();
        }
    }
}
