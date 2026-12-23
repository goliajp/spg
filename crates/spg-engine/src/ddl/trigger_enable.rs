//! `ALTER TABLE t { ENABLE [REPLICA | ALWAYS] | DISABLE } TRIGGER
//! { name | ALL | USER }`: the `tgenabled` letter of a table's triggers.
//! ALL takes in the internal triggers of the foreign keys the table takes
//! part in, which only a superuser may switch, as on PostgreSQL 18.6:
//! `pg_dump --disable-triggers` loads each table between a DISABLE and an
//! ENABLE TRIGGER ALL, its keys unchecked meanwhile.

use alloc::string::String;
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
        self.switchable(tbl, enabled, "TRIGGER")?;
        let internal: Vec<ri_triggers::Internal> =
            ri_triggers::on_table(self.active_catalog(), tbl)
                .into_iter()
                .filter(|t| match &which {
                    TriggerSelector::All => true,
                    TriggerSelector::User => false,
                    TriggerSelector::Named(n) => &t.name == n,
                })
                .collect();
        // a deferrable key's recheck trigger is switched with them; SPG does not record its letter
        let unique: Vec<String> =
            crate::system_catalog::unique_triggers::on_table(self.active_catalog(), tbl)
                .into_iter()
                .filter(|name| match &which {
                    TriggerSelector::All => true,
                    TriggerSelector::User => false,
                    TriggerSelector::Named(n) => name == n,
                })
                .collect();
        // the first by name, the order PostgreSQL reads a table's triggers in
        let first = (internal.iter().map(|t| &t.name)).chain(&unique).min();
        if let (Some(name), false) = (first, self.is_superuser()) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("42501"),
                message: alloc::format!("permission denied: \"{name}\" is a system trigger"),
            });
        }
        let mut touched = !internal.is_empty() || !unique.is_empty();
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
                "trigger \"{name}\" for table \"{}\" does not exist",
                spg_sql::namespace::relname(tbl)
            )));
        }
        Ok(())
    }
}

impl Engine {
    /// `ALTER TABLE t { ENABLE [REPLICA | ALWAYS] | DISABLE } RULE name`.
    pub(crate) fn alter_set_rule_enabled(
        &mut self,
        tbl: &str,
        name: &str,
        enabled: u8,
    ) -> Result<(), EngineError> {
        self.switchable(tbl, enabled, "RULE")?;
        let cat = self.active_catalog_mut();
        let key = cat
            .get(tbl)
            .map_or_else(|| tbl.into(), |t| t.schema().name.clone());
        match (cat.rules_mut().iter_mut()).find(|r| r.name == name && r.table == key) {
            Some(r) => {
                r.enabled = enabled;
                Ok(())
            }
            None => Err(EngineError::Unsupported(alloc::format!(
                "rule \"{name}\" for relation \"{}\" does not exist",
                spg_sql::namespace::bare_of(&key)
            ))),
        }
    }

    /// A table's triggers and rules can be switched; a view's cannot, as
    /// PostgreSQL 18.6 says.
    fn switchable(&self, tbl: &str, enabled: u8, what: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if cat.get(tbl).is_some() {
            return Ok(());
        }
        let shown = spg_sql::namespace::bare_of(tbl);
        if !cat.has_view(tbl) {
            return Err(EngineError::Unsupported(alloc::format!(
                "relation \"{shown}\" does not exist"
            )));
        }
        let action = match enabled {
            b'D' => "DISABLE",
            b'R' => "ENABLE REPLICA",
            b'A' => "ENABLE ALWAYS",
            _ => "ENABLE",
        };
        Err(EngineError::Hinted {
            hint: String::from("DETAIL:  This operation is not supported for views."),
            inner: alloc::boxed::Box::new(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("42809"),
                message: alloc::format!(
                    "ALTER action {action} {what} cannot be performed on relation \"{shown}\""
                ),
            }),
        })
    }

    /// PostgreSQL will not alter a table whose foreign keys still have
    /// checks queued for COMMIT in this transaction. Release 9.1.0 did.
    pub(crate) fn refuse_pending_trigger_events(&self, table: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(key) = cat.get(table).map(|t| t.schema().name.clone()) else {
            return Ok(());
        };
        let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx)) else {
            return Ok(());
        };
        let pending =
            (st.deferred_fk_keys.iter()).any(|((t, _), keys)| !keys.is_empty() && *t == key);
        if pending && !crate::replay_mode::older_release() {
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
