//! MySQL's CREATE and ALTER DATABASE: the collation a database was given
//! is that of a table made in it without one.

use alloc::string::String;

use spg_sql::mysql_database::MysqlDatabase;

use crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION as DEFAULT;
use crate::{Engine, EngineError, QueryResult};

/// The databases MySQL itself has.
const SYSTEM: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];

impl Engine {
    /// The collation of database `db`; the server's for one given none.
    pub(crate) fn mysql_database_collation(&self, db: &str) -> &str {
        if db == "information_schema" {
            return "utf8mb3_general_ci";
        }
        let given = self.active_catalog().mysql_database_collation(db);
        given.unwrap_or(DEFAULT)
    }

    /// The collation a table named `key` takes when it names none.
    pub(crate) fn mysql_collation_for(&self, key: &str) -> String {
        match spg_sql::namespace::database_of(key).filter(|d| !d.is_empty()) {
            Some(db) => self.mysql_database_collation(db).into(),
            None => self
                .mysql_database_collation(&self.mysql_schema_name())
                .into(),
        }
    }

    /// `@@character_set_database` and `@@collation_database`: the session's
    /// database's, the server's when it is on none.
    pub(crate) fn mysql_database_variable(&self, name: &str) -> Option<&str> {
        let collation = || {
            self.mysql_database_collation(self.session_param("spg.database")?)
                .into()
        };
        let collation = || Option::<&str>::unwrap_or(collation(), DEFAULT);
        match name {
            "collation_database" => Some(collation()),
            "character_set_database" => Some(crate::mysql_decl::charset_of(collation())),
            _ => None,
        }
    }

    pub(crate) fn exec_mysql_database(
        &mut self,
        s: MysqlDatabase,
    ) -> Result<QueryResult, EngineError> {
        let o = &s.options;
        let mut warns = alloc::vec::Vec::new();
        let collation = crate::mysql_decl::collation_of(
            o.charset.as_deref(),
            o.collation.as_deref(),
            &mut warns,
        )?;
        self.sess_mut().mysql_stmt_warnings.append(&mut warns);
        let name = match s.name {
            Some(n) => n,
            None => (self.session_param("spg.database").map(String::from))
                .ok_or_else(|| EngineError::Unsupported("No database selected".into()))?,
        };
        let exists = self.mysql_database_exists(&name) || SYSTEM.contains(&name.as_str());
        if s.create && exists {
            let message = alloc::format!("Can't create database '{name}'; database exists");
            if !s.if_not_exists {
                return Err(EngineError::Unsupported(message));
            }
            self.mysql_note(1007, message);
            return Ok(QueryResult::CommandOk {
                affected: 1,
                modified_catalog: false,
            });
        }
        if s.create {
            self.check_create_database_owner(None)?;
            self.check_create_database()?;
            self.active_catalog_mut().record_created_database(&name);
            self.record_database_owner(&name, None);
        } else {
            if !exists {
                return Err(EngineError::Unsupported(alloc::format!(
                    "Database '{name}' doesn't exist"
                )));
            }
            self.check_drop_database(&name)?;
        }
        if let Some(c) = collation {
            let kept = (c != DEFAULT).then_some(c);
            self.active_catalog_mut()
                .set_mysql_database_collation(&name, kept);
        }
        Ok(QueryResult::CommandOk {
            affected: 1,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// `USE name` and COM_INIT_DB. A server no database was made on takes
    /// any name, as it does at the login that first writes to it.
    ///
    /// # Errors
    /// MySQL's 1049 for a database there is none of.
    pub fn use_mysql_database(&mut self, name: &str) -> Result<(), EngineError> {
        if self.sess().speaks_mysql {
            crate::mysql_names::check(name)?;
            if !self.mysql_may_use_database(name) {
                let user = self.session_user();
                return Err(EngineError::Unsupported(Self::mysql_database_denied(
                    user, name,
                )));
            }
        }
        let cat = self.active_catalog();
        // a datadir that was given no name is `spg`, and any name until it has another
        let named = match cat.home_database() {
            Some(_) => true,
            None => name != "spg" && !cat.created_databases().is_empty(),
        };
        if self.sess().speaks_mysql
            && named
            && !self.mysql_database_exists(name)
            && !SYSTEM.contains(&name)
        {
            return Err(Self::unknown_database(name));
        }
        self.set_session_database(name);
        Ok(())
    }

    /// The second column of `SHOW CREATE DATABASE`.
    pub(crate) fn mysql_create_database_text(
        &self,
        name: &str,
        if_not_exists: bool,
    ) -> Result<String, EngineError> {
        if !self.mysql_database_exists(name) && !SYSTEM.contains(&name) {
            return Err(Self::unknown_database(name));
        }
        let collation = self.mysql_database_collation(name);
        let set = crate::mysql_decl::charset_of(collation);
        let implied = crate::collate::charset_default_collation(set) == Some(collation);
        let collate = if implied && set != "utf8mb4" {
            String::new()
        } else {
            alloc::format!(" COLLATE {collation}")
        };
        let exists = if if_not_exists {
            "/*!32312 IF NOT EXISTS*/ "
        } else {
            ""
        };
        let name = crate::show::column_text::name(name);
        Ok(alloc::format!(
            "CREATE DATABASE {exists}{name} /*!40100 DEFAULT CHARACTER SET {set}{collate} */ \
             /*!80016 DEFAULT ENCRYPTION='N' */"
        ))
    }
}
