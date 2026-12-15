//! A MySQL trigger found by its name, and who may see or drop one: an
//! account holding TRIGGER on its table.

use spg_storage::{TriggerDef, priv_bits};

use super::refused;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// The MySQL trigger named `name` in the session's database, or keyed `name` in its own.
    pub(super) fn mysql_trigger(&self, name: &str) -> Option<&TriggerDef> {
        let cat = self.active_catalog();
        let here = cat.in_this_database("t");
        let here = match spg_sql::namespace::database_of(name) {
            Some(db) if !self.mysql_database_exists(db) => return None,
            Some(db) => cat.created_databases().contains(db).then_some(db),
            None => spg_sql::namespace::database_of(&here),
        };
        let name = spg_sql::namespace::bare_of(name);
        (cat.triggers().iter()).find(|t| {
            t.mysql.is_some()
                && t.name.eq_ignore_ascii_case(name)
                && spg_sql::namespace::database_of(&t.table) == here
        })
    }

    /// [`Self::mysql_trigger`], in MySQL's words where there is none.
    pub(super) fn require_mysql_trigger(&self, name: &str) -> Result<&TriggerDef, EngineError> {
        if let Some(t) = self.mysql_trigger(name) {
            return Ok(t);
        }
        self.refuse_unknown_database(name)?;
        Err(refused("Trigger does not exist".into()))
    }

    /// Whether the session's account sees `t` in `SHOW TRIGGERS` and
    /// `information_schema.triggers`; PostgreSQL's lists every trigger.
    pub(crate) fn lists_trigger(&self, t: &TriggerDef) -> bool {
        !self.sess().speaks_mysql || self.acl_holds(&t.table, priv_bits::TRIGGER)
    }

    /// MySQL's `DROP TRIGGER [IF EXISTS] name`.
    pub(super) fn exec_drop_mysql_trigger(
        &mut self,
        name: &str,
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        let t = match self.require_mysql_trigger(name) {
            Ok(t) => t,
            Err(_) if if_exists => {
                self.mysql_note(1360, "Trigger does not exist".into());
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                });
            }
            Err(e) => return Err(e),
        };
        self.acl_require(&t.table, priv_bits::TRIGGER)?;
        let (name, table) = (t.name.clone(), t.table.clone());
        self.active_catalog_mut().drop_trigger(&name, &table);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}
