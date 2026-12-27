//! What a statement, or a PL/pgSQL block with an EXCEPTION clause, goes back
//! to when it is undone alone: MySQL's failed statement, one that has to wait
//! and run again, and what an EXCEPTION caught.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::sync::Arc;

use spg_sql::ast::Statement;
use spg_storage::Catalog;

use super::ddl_waits::never_waits_after_writing;
use super::{TxStmtClass, classify_stmt_for_tx};
use crate::cursor::CursorNumbers;
use crate::routine_settings::LocalsMark;
use crate::section_safety::SectionFacts;
use crate::shared_value::{Settings, Shared};
use crate::users::UserStore;
use crate::{Engine, TxId};

/// A transaction's copy of the database with all that COMMIT merges it by.
/// One without the other loses what others committed, so they are kept and
/// put back as one value.
#[derive(Debug, Default, Clone)]
pub(crate) struct TxCopy {
    /// The copy: cloned from the committed catalog at BEGIN, written by the
    /// transaction, merged into it at COMMIT.
    pub(crate) catalog: Catalog,
    /// What `catalog` has of the committed catalog: as of BEGIN, the move
    /// onto a copy, a rebase, a table's fold; may be newer than
    /// `rebased_at_epoch`. COMMIT merges three ways against it and folds each
    /// table that is no longer this one. Shared with the marks and savepoints
    /// that hold it.
    pub(crate) aligned: Arc<Catalog>,
    /// The commit epoch of that rebase: while it has not moved, nothing was
    /// committed since and the rebase is skipped. An extra bump only costs a
    /// rebase; a missed one would be wrong.
    pub(crate) rebased_at_epoch: u64,
    /// Tables it locked beyond writing rows: COMMIT installs them as the
    /// copy has them.
    pub(crate) exclusive_tables: Shared<BTreeSet<String>>,
    pub(crate) table_metadata: Shared<crate::ddl::column_statistics::TableMetadataChanges>,
    /// The copy of the role table, made by its first role DDL and merged in
    /// at COMMIT. Other sessions and the login read the committed one: an
    /// uncommitted role can neither log in nor be seen elsewhere.
    pub(crate) users: Option<Arc<UserStore>>,
    /// The committed role table `users` was copied from.
    pub(crate) users_start: Option<Arc<UserStore>>,
}

impl TxCopy {
    /// A copy of `committed`, which stands at `epoch`. Its changed tables are
    /// those the transaction changes, so it begins with none.
    pub(crate) fn of(committed: &Catalog, epoch: u64) -> Self {
        let mut catalog = committed.clone();
        catalog.clear_dirty_tables();
        Self {
            catalog,
            aligned: Arc::new(committed.clone()),
            rebased_at_epoch: epoch,
            exclusive_tables: Shared::default(),
            table_metadata: Shared::default(),
            users: None,
            users_start: None,
        }
    }

    pub(crate) fn image(&self, cursors: CursorNumbers) -> CopyImage {
        CopyImage {
            copy: self.clone(),
            cursors,
        }
    }
}

/// The copy as a savepoint finds it, with the numbers the cursors open then
/// know its tables by.
#[derive(Debug, Clone)]
pub(crate) struct CopyImage {
    pub(crate) copy: TxCopy,
    pub(crate) cursors: CursorNumbers,
}

/// Where [`Engine::undo_statement`] goes back to. A block in a loop takes one
/// each turn and moves it about: what is large in it stays behind a pointer.
#[derive(Debug)]
pub(crate) struct StatementMark {
    on: WorkedOn,
    /// the cursors open
    cursors: CursorNumbers,
    /// the settings changed outside a transaction block
    locals: LocalsMark,
    settings: Option<TxSettings>,
}

/// The database the statement works on.
#[derive(Debug)]
enum WorkedOn {
    Committed {
        catalog: Box<Catalog>,
        users: Arc<UserStore>,
        /// the COMMITs its procedure had run
        commits: u32,
    },
    Copy(Box<CopyMark>),
}

/// A transaction on a copy: the copy, and its records beside it.
#[derive(Debug)]
struct CopyMark {
    copy: TxCopy,
    fresh_tables: crate::copy_freeze::FreshMark,
    statistics: Shared<crate::statistics::in_transaction::ByTable>,
    /// how many sequences the transaction had restarted
    restarts: usize,
}

/// A transaction block's settings, and those its COMMIT keeps, if it had
/// changed any.
#[derive(Debug)]
struct TxSettings {
    now: Settings,
    kept: Option<Settings>,
}

impl Engine {
    /// The mark of a statement that may have to be undone alone. MySQL
    /// undoes a failed statement and keeps the transaction, where
    /// PostgreSQL's whole block is aborted; on both, a statement that writes
    /// and then finds it must wait starts over. Taken once the copy has what
    /// others committed, as it is when the statement runs again.
    pub(crate) fn mark_if_undone_alone(
        &self,
        stmt: &Statement,
        facts: Option<&SectionFacts>,
    ) -> Option<StatementMark> {
        let undone = match classify_stmt_for_tx(stmt) {
            TxStmtClass::TxControl => false,
            // a DO, a CALL, most DDL: any part of it may have to wait
            TxStmtClass::Other => {
                self.sess().speaks_mysql
                    || !never_waits_after_writing(stmt)
                    || self.active_catalog().has_event_triggers()
            }
            TxStmtClass::Dml(_) | TxStmtClass::ReadOnly => {
                self.sess().speaks_mysql || facts.is_some_and(|f| self.may_stop_halfway(f))
            }
        };
        let on_a_copy = undone && self.own_open_tx().is_some() && !self.own_tx_in_place();
        on_a_copy.then(|| self.statement_mark())
    }

    pub(crate) fn statement_mark(&self) -> StatementMark {
        let tx = self.own_open_tx();
        let state = tx.and_then(|tx| self.tx_catalogs.get(&tx));
        let on = match state.filter(|st| !st.in_place) {
            Some(st) => WorkedOn::Copy(Box::new(CopyMark {
                copy: st.copy.clone(),
                fresh_tables: st.fresh_tables.mark(),
                statistics: st.statistics.mark(),
                restarts: st.sequence_undo.len(),
            })),
            // a copy taken later has a base of its own
            None => WorkedOn::Committed {
                catalog: Box::new(self.world.catalog.clone()),
                users: self.world.users.clone(),
                commits: self.routine_commits(),
            },
        };
        // MySQL's variables are not transactional
        let settings = tx
            .filter(|_| !self.in_mysql_dialect())
            .map(|tx| TxSettings {
                now: self.sess().session_params.clone(),
                kept: self.tx_gucs.get(&tx).map(|g| g.kept.clone()),
            });
        StatementMark {
            on,
            cursors: self.cursor_numbers(),
            locals: crate::routine_settings::locals_mark(),
            settings,
        }
    }

    /// [`Self::statement_mark`] for a block with an EXCEPTION clause, which
    /// PostgreSQL runs as a subtransaction.
    pub(crate) fn block_mark(&mut self) -> StatementMark {
        let mark = self.statement_mark();
        if matches!(mark.on, WorkedOn::Copy(_)) {
            self.with_tx_marks(|f, _| f.savepoint(""));
        }
        mark
    }

    /// The block `mark` was taken for ended with nothing to undo.
    pub(crate) fn release_block(&mut self, mark: &StatementMark) {
        if matches!(mark.on, WorkedOn::Copy(_)) {
            self.with_tx_marks(|f, _| f.release(""));
        }
    }

    /// Take back what was done since `mark`. A sequence keeps the numbers it
    /// gave out, a cursor stays where it was moved to and closed if it was,
    /// the locks stay to the end of the transaction, and a notice
    /// goes to the client (only a statement that runs again takes its own
    /// back, where it ends). The row changes held for materialized views need nothing:
    /// a statement hands them over when it has succeeded.
    pub(crate) fn undo_statement(&mut self, mark: StatementMark) {
        let mut same_tx = true;
        match mark.on {
            WorkedOn::Committed {
                catalog,
                users,
                commits,
            } => {
                self.put_catalog_back(*catalog);
                // what a procedure's COMMIT kept stays
                same_tx = self.routine_commits() == commits;
                if same_tx && !Arc::ptr_eq(&users, &self.world.users) {
                    self.world.users = users;
                }
            }
            WorkedOn::Copy(copy) => self.put_copy_back(*copy, &mark.cursors),
        }
        self.roll_locals_back(mark.locals);
        if let Some(settings) = mark.settings {
            self.put_settings_back(settings);
        }
        if same_tx {
            let open = |nth| mark.cursors.iter().any(|(n, _)| *n == nth);
            self.sess_mut().cursors.retain(|_, c| open(c.nth));
        }
    }

    fn put_copy_back(&mut self, mark: CopyMark, cursors: &CursorNumbers) {
        let Some(tx) = self.own_open_tx() else {
            return;
        };
        self.write_out_draws();
        if let Some(left) = self.roll_back_to_copy(tx, mark.copy, cursors) {
            self.carry_draws(&left);
        }
        // last: what was drawn after a restart is not to be carried
        self.undo_restarts_since(tx, mark.restarts);
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.fresh_tables.go_back(mark.fresh_tables);
            st.statistics.go_back(mark.statistics);
        }
    }

    /// Put `copy` back as that of `tx`, and what the cursors open then held;
    /// the one it replaces. The next statement rebases it if others have
    /// committed since its last rebase.
    pub(crate) fn put_image_back(
        &mut self,
        tx: TxId,
        copy: TxCopy,
        cursors: &CursorNumbers,
    ) -> Option<TxCopy> {
        let state = self.tx_catalogs.get_mut(&tx)?;
        let settled =
            (!state.copy.aligned.same_oids(&copy.aligned)).then(|| Arc::clone(&copy.aligned));
        let left = core::mem::replace(&mut state.copy, copy);
        self.put_cursor_numbers_back(cursors, settled.as_deref());
        Some(left)
    }

    fn put_settings_back(&mut self, was: TxSettings) {
        let Some(tx) = self.own_open_tx() else {
            return;
        };
        let first = if let Some(kept) = was.kept {
            if let Some(g) = self.tx_gucs.get_mut(&tx) {
                g.kept = kept;
            }
            false
        } else {
            self.tx_gucs.remove(&tx).is_some()
        };
        if !first && self.sess().session_params == was.now {
            return;
        }
        // the image outside the transaction is made of its record
        self.sess_settings_mut();
        self.install_settings(&was.now);
        self.refresh_render_style();
    }
}
