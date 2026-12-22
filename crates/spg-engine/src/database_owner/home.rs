//! The datadir's own database: the one a connection reaches unless it
//! names a database `CREATE DATABASE` made. It takes the name the server
//! is started with, else the name the session that first creates an
//! object or writes a row connected under. Before that the database is
//! empty, so connections under different names share nothing; after it,
//! a name that is neither this one, a made database's, nor a maintenance
//! database's is refused, as PostgreSQL refuses a database that does not
//! exist, instead of letting a second application share the first one's
//! data under a name of its own.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::Statement;

use crate::{Engine, EngineError};

/// Names a tool connects to before any database of its own exists. They
/// reach the datadir's database and never name it.
const MAINTENANCE: [&str; 2] = ["postgres", "template1"];

/// Statements that put something in the database: the first of them to
/// succeed names it.
pub(crate) fn fills_database(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::CreateTable(_)
            | Statement::CreateIndex(_)
            | Statement::CreateView(_)
            | Statement::CreateMaterializedView(_)
            | Statement::CreateSequence(_)
            | Statement::CreateSchema(_)
            | Statement::CreateFunction(_)
            | Statement::CreateAggregate { .. }
            | Statement::CreateType(_)
            | Statement::CreateDomain(_)
            | Statement::CreateExtension(_)
            | Statement::CreateTrigger(_)
            | Statement::AlterTable(_)
            | Statement::Insert(_)
            | Statement::Update(_)
            | Statement::Delete(_)
            | Statement::Merge(_)
            | Statement::CopyFromFile { .. }
            | Statement::CopyFromStdin { .. }
            | Statement::Truncate { .. }
    )
}

impl Engine {
    /// The datadir's own database's name, once it has one.
    #[must_use]
    pub fn home_database(&self) -> Option<String> {
        self.active_catalog().home_database().map(String::from)
    }

    /// Name the datadir's own database, as the server's `POSTGRES_DB`
    /// does; `false` when it already has a name, which stays.
    pub fn name_home_database(&mut self, name: &str) -> bool {
        self.home_database().is_none() && self.active_catalog_mut().name_home_database(name)
    }

    /// Why a connection may not open the database `name`, as PostgreSQL
    /// says it at connection time: `(sqlstate, message)`.
    #[must_use]
    pub fn database_refusal(&self, name: &str) -> Option<(&'static str, String)> {
        let cat = self.active_catalog();
        if cat.created_databases().contains(name) {
            return None;
        }
        if name == "template0" {
            let msg = format!("database \"{name}\" is not currently accepting connections");
            return Some(("55000", msg));
        }
        match cat.home_database() {
            Some(home) if home != name && !MAINTENANCE.contains(&name) => {
                Some(("3D000", format!("database \"{name}\" does not exist")))
            }
            _ => None,
        }
    }

    /// After a statement that [`fills_database`] succeeds: the datadir's
    /// database takes the name this session connected under, when it has
    /// none and the session is in it under a name of its own.
    pub(crate) fn name_home_by_write(&mut self) {
        if let Some(db) = self.name_for_home().map(String::from) {
            self.active_catalog_mut().name_home_database(&db);
        }
    }

    /// The name a write of this session gives the datadir's database.
    pub(crate) fn name_for_home(&self) -> Option<&str> {
        let cat = self.active_catalog();
        // a MySQL database is a schema here, never the datadir's database
        if cat.home_database().is_some() || self.sess().speaks_mysql {
            return None;
        }
        self.session_param("spg.database")
            .filter(|db| !MAINTENANCE.contains(db) && !cat.created_databases().contains(*db))
    }

    /// The other connections in the database `name`.
    pub(crate) fn pids_using_database(&self, name: &str) -> alloc::vec::Vec<u32> {
        self.activity_provider
            .map_or_else(alloc::vec::Vec::new, |rows| {
                let me = crate::host::backend_pid();
                let rows = rows();
                let others = rows.iter().filter(|r| r.database == name && r.pid != me);
                others.map(|r| r.pid).collect()
            })
    }

    pub(crate) fn others_using_database(&self, name: &str) -> usize {
        self.pids_using_database(name).len()
    }

    /// PostgreSQL's 55006 for a database other connections are in.
    pub(crate) fn database_in_use(name: &str, others: usize) -> EngineError {
        let sessions = if others == 1 {
            String::from("There is 1 other session using the database.")
        } else {
            format!("There are {others} other sessions using the database.")
        };
        EngineError::Unsupported(format!(
            "database \"{name}\" is being accessed by other users\nDETAIL:  {sessions}"
        ))
    }
}
