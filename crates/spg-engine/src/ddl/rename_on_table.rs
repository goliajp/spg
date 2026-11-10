//! `ALTER {TRIGGER | RULE} name ON table RENAME TO new_name`.

use alloc::format;

use spg_sql::namespace::bare_of;

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    pub(crate) fn exec_rename_on_table(
        &mut self,
        rule: bool,
        name: &str,
        table: &str,
        new_name: &str,
    ) -> Result<QueryResult, EngineError> {
        let kind = if rule { "rule" } else { "trigger" };
        let key = if rule {
            self.active_catalog().stored_relation_key(table)
        } else {
            self.trigger_target(table).unwrap_or_else(|_| table.into())
        };
        let cat = self.active_catalog();
        let named = |n: &str| {
            if rule {
                cat.rules().iter().any(|r| r.name == n && r.table == key)
            } else {
                cat.triggers().iter().any(|t| t.name == n && t.table == key)
            }
        };
        if !named(name) {
            return self.dependent_missing(kind, name, table, false);
        }
        if name != new_name && named(new_name) {
            return Err(EngineError::Unsupported(format!(
                "{kind} \"{new_name}\" for relation \"{}\" already exists",
                bare_of(&key)
            )));
        }
        let cat = self.active_catalog_mut();
        if rule {
            for r in cat
                .rules_mut()
                .iter_mut()
                .filter(|r| r.name == name && r.table == key)
            {
                r.name = new_name.into();
            }
        } else {
            for t in cat
                .triggers_mut()
                .iter_mut()
                .filter(|t| t.name == name && t.table == key)
            {
                t.name = new_name.into();
            }
            crate::system_catalog::ri_triggers::move_trigger(cat, &key, name, new_name);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}
