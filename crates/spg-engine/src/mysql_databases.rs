//! MySQL's databases, which a qualified name names: `db.t` is table `t`
//! of database `db`, whichever database the session is on. A name whose
//! database does not exist answers as MySQL 9.7 does: `Unknown database
//! 'db'` (1049); a missing table of a database that does, `Table 'db.t'
//! doesn't exist` (1146), naming that database rather than the session's.

use alloc::string::String;

use crate::{Engine, EngineError};

mod access;

impl Engine {
    /// Whether `db` is a database here: one CREATE DATABASE made, or the
    /// datadir's own.
    pub(crate) fn mysql_database_exists(&self, db: &str) -> bool {
        let cat = self.active_catalog();
        cat.home_database() == Some(db) || cat.created_databases().iter().any(|d| d == db)
    }

    /// MySQL's answer to a name in database `db` there is none of.
    pub(crate) fn unknown_database(db: &str) -> EngineError {
        EngineError::Unsupported(alloc::format!("Unknown database '{db}'"))
    }

    /// A missing table named with its database, in MySQL's words.
    pub(crate) fn mysql_missing_table(&self, e: EngineError) -> EngineError {
        let EngineError::Storage(spg_storage::StorageError::TableNotFound { name }) = &e else {
            return e;
        };
        let Some(db) = spg_sql::namespace::database_of(name).filter(|d| !d.is_empty()) else {
            return e;
        };
        if !self.mysql_database_exists(db) {
            return Self::unknown_database(db);
        }
        let table = String::from(spg_sql::namespace::bare_of(name));
        EngineError::Unsupported(alloc::format!("Table '{db}.{table}' doesn't exist"))
    }

    /// Refuses to make a relation in a database there is none of.
    pub(crate) fn refuse_unknown_database(&self, key: &str) -> Result<(), EngineError> {
        match spg_sql::namespace::database_of(key).filter(|d| !d.is_empty()) {
            Some(db) if self.sess().speaks_mysql && !self.mysql_database_exists(db) => {
                Err(Self::unknown_database(db))
            }
            _ => Ok(()),
        }
    }
}
