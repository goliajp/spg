//! A follower's client sessions are read-only, as a PostgreSQL hot standby's
//! are.
//!
//! Measured on a PostgreSQL 18.6 standby (`pg_basebackup -R`):
//! `pg_is_in_recovery()` and `transaction_read_only` are true, while
//! `default_transaction_read_only` stays `off` and may be set; every write
//! fails as in a read-only transaction (25006 `cannot execute INSERT in a
//! read-only transaction`, `nextval()`, `SELECT FOR UPDATE` alike); COPY FROM,
//! VACUUM, ANALYZE, LISTEN, NOTIFY and LOCK TABLE stronger than ROW
//! EXCLUSIVE fail with 25006 `cannot execute COPY during recovery`; asking
//! for a read-write transaction (`BEGIN READ WRITE`, `SET TRANSACTION READ
//! WRITE`, `SET transaction_read_only = off`) fails with 0A000 `cannot set
//! transaction read-write mode during recovery`.
//!
//! MySQL 9.7.4 with `super_read_only = 1` answers every refused statement,
//! `START TRANSACTION READ WRITE` included, with 1290 and one sentence, and
//! allows `SELECT … FOR SHARE`; `@@transaction_read_only` stays 0.
//!
//! Only the handles the server gives client connections are marked: replay
//! of the primary's log runs on a handle of its own and writes.

use spg_sql::ast::{LockStrength, SetValue, Statement, TableLockMode};

use crate::{Engine, EngineError};

const MYSQL_SUPER_READ_ONLY: &str = "The MySQL server is running with the --super-read-only option so it cannot execute this statement";

impl Engine {
    /// Mark this handle as a follower's client session (see the module docs).
    pub fn set_in_recovery(&mut self, on: bool) {
        self.in_recovery = on;
    }

    /// Session `id` replays a transaction whose next record does not apply:
    /// it stays open and gives up its table locks, which its end would.
    pub fn release_replayed_locks(&mut self, id: u32) {
        let own = self.current_session();
        self.set_current_session(id);
        self.release_session_table_locks();
        self.set_current_session(own);
    }

    /// `pg_is_in_recovery()` and `in_hot_standby` for this session.
    #[must_use]
    pub fn in_recovery(&self) -> bool {
        self.in_recovery
    }

    /// The mode of a transaction that names none: always read-only on a
    /// follower, whatever `default_transaction_read_only` says. Not for a
    /// MySQL session: MySQL's replica keeps `@@transaction_read_only` at 0
    /// and refuses by statement ([`Self::recovery_refusal`]).
    pub(crate) fn tx_default_read_only(&self) -> bool {
        (self.in_recovery && !self.sess().speaks_mysql) || self.default_read_only()
    }

    /// The refusal of a request for a read-write transaction (`read_only` is
    /// `Some(false)`) on a follower.
    pub(crate) fn refuse_read_write_in_recovery(
        &self,
        read_only: Option<bool>,
    ) -> Result<(), EngineError> {
        if !self.in_recovery || read_only != Some(false) {
            return Ok(());
        }
        Err(if self.sess().speaks_mysql {
            mysql_refusal()
        } else {
            EngineError::Raised {
                sqlstate: "0A000".into(),
                message: "cannot set transaction read-write mode during recovery".into(),
            }
        })
    }

    /// What a follower refuses before the read-only check: the commands PG
    /// refuses during recovery even where a read-only transaction may run
    /// them, and on the MySQL wire every write, in MySQL's sentence.
    pub(crate) fn recovery_refusal(&self, stmt: &Statement) -> Result<(), EngineError> {
        if !self.in_recovery {
            return Ok(());
        }
        if self.sess().speaks_mysql {
            let refused = match stmt {
                Statement::Select(sel) => sel
                    .locking
                    .as_ref()
                    .is_some_and(|l| l.strength != LockStrength::Share),
                Statement::MysqlLockTables(tables) => tables.iter().any(|(_, write)| *write),
                Statement::Analyze(_) | Statement::MysqlMaintain(..) => true,
                other => other.read_only_violation_tag().is_some(),
            };
            return if refused {
                Err(mysql_refusal())
            } else {
                Ok(())
            };
        }
        let command = match stmt {
            Statement::CopyFromFile { .. }
            | Statement::CopyFromStdin { .. }
            | Statement::CopyStatementTriggers { .. } => "COPY",
            Statement::LockTable { mode, .. } if *mode > TableLockMode::RowExclusive => {
                "LOCK TABLE"
            }
            Statement::Vacuum { .. } => "VACUUM",
            Statement::Analyze(_) => "ANALYZE",
            Statement::Listen(_) => "LISTEN",
            Statement::Notify { .. } => "NOTIFY",
            // stored as a plain parameter elsewhere, so asked here
            Statement::SetParameter {
                name,
                value: SetValue::String(v) | SetValue::Ident(v) | SetValue::Number(v),
                ..
            } if name.eq_ignore_ascii_case("transaction_read_only") => {
                return self.refuse_read_write_in_recovery(crate::guc_values::parse_bool(v));
            }
            _ => return Ok(()),
        };
        Err(during_recovery(command))
    }

    /// COPY FROM, which the wire runs without dispatching a statement.
    pub fn refuse_copy_from_in_recovery(&self) -> Result<(), EngineError> {
        if !self.in_recovery {
            return Ok(());
        }
        Err(if self.sess().speaks_mysql {
            mysql_refusal()
        } else {
            during_recovery("COPY")
        })
    }
}

fn during_recovery(command: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: "25006".into(),
        message: alloc::format!("cannot execute {command} during recovery"),
    }
}

fn mysql_refusal() -> EngineError {
    EngineError::Raised {
        sqlstate: "HY000".into(),
        message: MYSQL_SUPER_READ_ONLY.into(),
    }
}
