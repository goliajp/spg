//! `ALTER TABLE t { ENABLE [REPLICA | ALWAYS] | DISABLE } TRIGGER
//! { name | ALL | USER }`: the `tgenabled` letter of a table's triggers.
//! ALL takes in the internal triggers of the foreign keys the table takes
//! part in, which only a superuser may switch, as on PostgreSQL 18.6:
//! `pg_dump --disable-triggers` loads each table between a DISABLE and an
//! ENABLE TRIGGER ALL, its keys unchecked meanwhile.

use alloc::vec::Vec;

use spg_sql::ast::TriggerSelector;

use crate::system_catalog::ri_triggers;
use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn alter_set_trigger_enabled(
        &mut self,
        tbl: &str,
        which: TriggerSelector,
        enabled: u8,
    ) -> Result<(), EngineError> {
        let internal: Vec<ri_triggers::Internal> =
            ri_triggers::on_table(self.active_catalog(), tbl)
                .into_iter()
                .filter(|t| match &which {
                    TriggerSelector::All => true,
                    TriggerSelector::User => false,
                    TriggerSelector::Named(n) => &t.name == n,
                })
                .collect();
        if let (Some(t), false) = (internal.first(), self.is_superuser()) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("42501"),
                message: alloc::format!("permission denied: \"{}\" is a system trigger", t.name),
            });
        }
        let mut touched = !internal.is_empty();
        let cat = self.active_catalog_mut();
        for t in internal {
            if let Some(fk) = (cat.get_by_key_mut(&t.owner))
                .and_then(|o| o.schema_mut().foreign_keys.get_mut(t.fk))
            {
                fk.ri_enabled[t.n] = enabled;
            }
        }
        for t in cat.triggers_mut().iter_mut() {
            let named = match &which {
                TriggerSelector::All | TriggerSelector::User => true,
                TriggerSelector::Named(n) => t.name.eq_ignore_ascii_case(n),
            };
            if named && t.table.eq_ignore_ascii_case(tbl) {
                t.enabled = enabled;
                touched = true;
            }
        }
        // ALL on a table without triggers changes nothing; a missing name raises
        if !touched && let TriggerSelector::Named(name) = &which {
            return Err(EngineError::Unsupported(alloc::format!(
                "trigger \"{name}\" for table \"{tbl}\" does not exist"
            )));
        }
        Ok(())
    }
}

impl Engine {
    /// PostgreSQL will not alter a table whose foreign keys still have
    /// checks queued for COMMIT in this transaction.
    pub(crate) fn refuse_pending_trigger_events(&self, table: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(key) = cat.get(table).map(|t| t.schema().name.clone()) else {
            return Ok(());
        };
        let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx)) else {
            return Ok(());
        };
        let pending = st.deferred_fk_keys.iter().any(|((t, _), keys)| {
            !keys.is_empty() && cat.get(t).is_some_and(|x| x.schema().name == key)
        });
        if pending {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("55006"),
                message: alloc::format!(
                    "cannot ALTER TABLE \"{}\" because it has pending trigger events",
                    spg_sql::namespace::bare_of(&key)
                ),
            });
        }
        Ok(())
    }
}
