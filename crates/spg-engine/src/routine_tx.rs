//! COMMIT and ROLLBACK inside a top-level DO block or CALL, as PostgreSQL
//! 18.6 runs them: a COMMIT keeps the work so far whatever becomes of the
//! rest of the statement, a ROLLBACK takes back the work since the last
//! one. Only a non-atomic body may: one a top-level DO or CALL runs
//! outside a transaction block, through no function or trigger, and
//! outside every block with an EXCEPTION clause.
//!
//! The statement is still logged as its text, which a recovery runs again
//! and which ends its transactions again where it did. One that fails
//! after a COMMIT keeps what it committed; the host logs it with how many
//! COMMITs it ran ([`Engine::routine_commits_kept`]), and a recovery stops
//! the statement at that COMMIT ([`Engine::set_replay_commit_limit`]); the
//! sequence values it drew after that COMMIT go with it, so a recovery
//! hands none of them out again.

use alloc::vec::Vec;
use spg_sql::ast::Statement;
use spg_storage::Catalog;

use crate::{Engine, EngineError, QueryResult};

/// The transaction state of the top-level DO or CALL running.
#[derive(Debug, Default)]
pub(crate) struct RoutineTx {
    /// whether a top-level DO or CALL outside a transaction block runs
    active: bool,
    /// the database as the statement began, then as of its last COMMIT
    point: Option<Catalog>,
    /// how many COMMITs the statement has run
    commits: u32,
    /// the COMMIT a recovery stops the statement at
    limit: Option<(u32, Vec<u8>)>,
    /// the statement stopped at that COMMIT
    stopped: bool,
    /// no statement has run since the last COMMIT or ROLLBACK
    fresh: bool,
    /// the bodies running that may not end the transaction: functions and triggers
    pub(crate) atomic_depth: u32,
    /// the blocks with an EXCEPTION clause running
    pub(crate) protected_depth: u32,
    /// how many cursors the session had opened before the statement
    cursors_before: u64,
    /// the COMMITs whose work the last top-level statement kept when it failed
    kept: Option<(u32, Vec<u8>)>,
    /// the limit the next top-level statement runs under
    next_limit: Option<(u32, Vec<u8>)>,
}

fn termination(message: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: "2D000".into(),
        message: message.into(),
    }
}

impl Engine {
    /// How many COMMITs of the last top-level statement kept their work
    /// although it failed, and the counters it had drawn past the last of
    /// them ([`spg_storage::Catalog::counters_beyond`]); `None` when it did
    /// not fail after one.
    pub fn routine_commits_kept(&self) -> Option<(u32, &[u8])> {
        (self.sess().routine_tx.kept.as_ref()).map(|(k, c)| (*k, c.as_slice()))
    }

    /// How many COMMITs the top-level statement running has run.
    pub(crate) fn routine_commits(&self) -> u32 {
        self.sess().routine_tx.commits
    }

    /// Run the next top-level statement only up to its `k`th COMMIT, and
    /// raise its counters as far, as [`Engine::routine_commits_kept`] said.
    pub fn set_replay_commit_limit(&mut self, limit: Option<(u32, Vec<u8>)>) {
        self.sess_mut().routine_tx.next_limit = limit;
    }

    /// A top-level statement begins; `start` is the database as it was.
    pub(crate) fn routine_tx_open(&mut self, stmt: &Statement, start: Option<&Catalog>) {
        if self.sess().routine_depth > 0 {
            return;
        }
        let ends_here = matches!(stmt, Statement::Call { .. } | Statement::DoBlock { .. })
            && self.own_open_tx().is_none();
        let cursors_before = self.sess().portals.opened;
        let t = &mut self.sess_mut().routine_tx;
        let limit = t.next_limit.take();
        *t = RoutineTx {
            active: ends_here && start.is_some(),
            point: start.filter(|_| ends_here).cloned(),
            limit,
            cursors_before,
            ..RoutineTx::default()
        };
    }

    /// A top-level statement ended with `result`. One that failed after a
    /// COMMIT is put back to that COMMIT, here, and `undo` is spent; one
    /// stopped at its replay limit ran as it was logged and succeeds.
    pub(crate) fn routine_tx_close(
        &mut self,
        result: Result<QueryResult, EngineError>,
        undo: Option<Catalog>,
    ) -> (Result<QueryResult, EngineError>, Option<Catalog>) {
        if self.sess().routine_depth > 0 || !self.sess().routine_tx.active {
            return (result, undo);
        }
        let t = core::mem::take(&mut self.sess_mut().routine_tx);
        // a statement the host runs again from its start keeps no COMMIT,
        // or the work before it would be done twice
        let again = matches!(
            result,
            Err(EngineError::LockWouldBlock
                | EngineError::DeferrableWouldBlock
                | EngineError::NeedsWriteSection
                | EngineError::NeedsRowSection(_))
        );
        if result.is_ok() || t.commits == 0 || again {
            return (result, undo);
        }
        let point = t.point.expect("an active statement keeps its point");
        // the values `nextval` drew are in the database only at the statement's end
        self.write_out_draws();
        let counters = self.world.catalog.counters_beyond(&point);
        let discarded = core::mem::replace(&mut self.world.catalog, point);
        self.carry_counters(&discarded, None);
        if let Some((_, logged)) = t.limit.as_ref().filter(|_| t.stopped) {
            // what the statement drew after its last COMMIT before it failed
            let _ = self.world.catalog.raise_counters(logged);
        }
        self.stmt_writer_version = None;
        self.sess_mut().routine_tx.kept = Some((t.commits, counters));
        let result = if t.stopped {
            Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: true,
            })
        } else {
            result
        };
        (result, None)
    }

    /// Whether what a motion of the session's `nth` cursor fails with is an
    /// error. The log holds a statement that succeeded and not the FETCHes
    /// before it, so run again it fails only where a block of its own
    /// catches that, over a cursor of its own.
    pub(crate) fn refuses_motion(&self, nth: u64) -> bool {
        let t = &self.sess().routine_tx;
        !crate::replay_mode::active() || t.protected_depth > 0 && nth > t.cursors_before
    }

    /// How deep in bodies and triggers the session is, for
    /// [`Self::set_body_depths`] to put back after a panic unwound out of them.
    pub(crate) fn body_depths(&self) -> (u32, u32, u32, u32) {
        let s = self.sess();
        let triggers = s.trigger_depth.load(core::sync::atomic::Ordering::Relaxed);
        let (routines, atomic) = (s.routine_depth, s.routine_tx.atomic_depth);
        (routines, atomic, triggers, self.epq.inside)
    }

    pub(crate) fn set_body_depths(
        &mut self,
        (routines, atomic, triggers, statements): (u32, u32, u32, u32),
    ) {
        self.epq.inside = statements;
        let s = self.sess_mut();
        s.routine_depth = routines;
        s.routine_tx.atomic_depth = atomic;
        s.trigger_depth
            .store(triggers, core::sync::atomic::Ordering::Relaxed);
    }

    /// A body begins (`by` 1) or ends (`by` -1); `atomic` for a function's or a trigger's.
    pub(crate) fn routine_entered(&mut self, atomic: bool, by: i32) {
        let s = self.sess_mut();
        s.routine_depth = s.routine_depth.saturating_add_signed(by);
        if atomic {
            s.routine_tx.atomic_depth = s.routine_tx.atomic_depth.saturating_add_signed(by);
        }
    }

    /// A statement a body runs: the transaction commands are answered
    /// here; any other leaves the transaction no longer fresh.
    pub(crate) fn routine_tx_statement(
        &mut self,
        stmt: &Statement,
    ) -> Option<Result<QueryResult, EngineError>> {
        let commit = match stmt {
            Statement::Commit | Statement::CommitAndChain => true,
            Statement::Rollback | Statement::RollbackAndChain => false,
            Statement::SetTransaction { .. } => return Some(self.routine_set_transaction(stmt)),
            _ => {
                self.sess_mut().routine_tx.fresh = false;
                return None;
            }
        };
        Some(self.routine_end(commit))
    }

    fn routine_end(&mut self, commit: bool) -> Result<QueryResult, EngineError> {
        let t = &self.sess().routine_tx;
        if !t.active || t.atomic_depth > 0 {
            return Err(termination("invalid transaction termination"));
        }
        if t.protected_depth > 0 {
            return Err(termination(if commit {
                "cannot commit while a subtransaction is active"
            } else {
                "cannot roll back while a subtransaction is active"
            }));
        }
        if commit {
            let now = self.world.catalog.clone();
            // the rows written so far stay committed; what follows draws a version of its own
            self.stmt_writer_version = None;
            let t = &mut self.sess_mut().routine_tx;
            t.point = Some(now);
            t.commits += 1;
            if t.limit.as_ref().is_some_and(|(k, _)| *k == t.commits) {
                t.stopped = true;
                return Err(termination("stopped at the COMMIT the log recorded"));
            }
        } else {
            let point = (self.sess().routine_tx.point.clone())
                .expect("an active statement keeps its point");
            self.put_catalog_back(point);
        }
        // the transaction the SET LOCALs so far were made in is over
        self.end_transaction_locals(None, !commit);
        self.sess_mut().routine_tx.fresh = true;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    /// `SET TRANSACTION` in a body, past the transaction's first query: a
    /// level other than its own and DEFERRABLE are refused, as PostgreSQL
    /// refuses them; right after a COMMIT or ROLLBACK anything goes.
    fn routine_set_transaction(&mut self, stmt: &Statement) -> Result<QueryResult, EngineError> {
        let ok = Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        });
        if core::mem::take(&mut self.sess_mut().routine_tx.fresh) {
            return ok;
        }
        let Statement::SetTransaction { modes, .. } = stmt else {
            return ok;
        };
        let too_late = |what: &str| EngineError::Raised {
            sqlstate: "25001".into(),
            message: alloc::format!("SET TRANSACTION {what} must be called before any query"),
        };
        if modes
            .isolation
            .is_some_and(|l| l != self.current_isolation_level())
        {
            return Err(too_late("ISOLATION LEVEL"));
        }
        if modes.deferrable.is_some() {
            return Err(too_late("[NOT] DEFERRABLE"));
        }
        ok
    }
}
