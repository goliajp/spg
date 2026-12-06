//! `DROP DATABASE`, as PostgreSQL orders its checks: the name, the
//! owner, the database the session is on, then the other connections in
//! it, which FORCE disconnects. MySQL 9.7 drops a database a connection
//! is on, this one's included, and the session is then on none.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    pub(crate) fn exec_drop_database(
        &mut self,
        name: &str,
        if_exists: bool,
        force: bool,
    ) -> Result<QueryResult, EngineError> {
        self.require_no_transaction_block("DROP DATABASE")?;
        let created = self.active_catalog().created_databases().contains(name);
        let home = self.active_catalog().home_database() == Some(name);
        let current = self.session_param("spg.database").unwrap_or("spg") == name;
        if !(created || home || current) {
            if self.sess().speaks_mysql {
                let message = format!("Can't drop database '{name}'; database doesn't exist");
                if !if_exists {
                    return Err(EngineError::Unsupported(message));
                }
                self.mysql_note(1008, message);
            } else if if_exists {
                self.notice(format!("database \"{name}\" does not exist, skipping"));
            }
            if if_exists {
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                });
            }
            return Err(EngineError::Unsupported(format!(
                "database \"{name}\" does not exist"
            )));
        }
        self.check_drop_database(name)?;
        let mysql = self.sess().speaks_mysql && created;
        if current && !mysql {
            return Err(EngineError::Unsupported(String::from(
                "cannot drop the currently open database",
            )));
        }
        if home {
            return Err(EngineError::Raised {
                sqlstate: Cow::Borrowed("0A000"),
                message: format!(
                    "database \"{name}\" holds this server's own data and cannot be dropped"
                ),
            });
        }
        let others = self.others_using_database(name);
        if others > 0 && !mysql {
            if !force {
                return Err(Self::database_in_use(name, others));
            }
            for pid in self.pids_using_database(name) {
                crate::host::signal_backend(pid, true);
            }
        }
        let mut affected = 0;
        for key in self.relations_in_database(name) {
            let cat = self.active_catalog();
            if mysql
                && Engine::temp_session_of(spg_sql::namespace::bare_of(&key)).is_none()
                && (cat.get_by_key(&key).is_some() || cat.views_all().contains_key(&key))
            {
                affected += 1;
            }
            self.drop_relation_key(&key);
        }
        self.made_database_acl_follows(name, None);
        let cat = self.active_catalog_mut();
        cat.forget_created_database(name);
        cat.clear_object_owner(spg_storage::NonTableKind::Database, name);
        if mysql && current {
            self.sess_settings_mut()
                .session_params
                .remove("spg.database");
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }
}
