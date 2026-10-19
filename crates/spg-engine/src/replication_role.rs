//! `session_replication_role`: which triggers fire in this session.
//!
//! A trigger (table or event) carries one of PostgreSQL's `tgenabled`
//! letters. In a `replica` session only `R` and `A` fire; otherwise only
//! `O` and `A`. A foreign key is four such triggers in PostgreSQL, each
//! with its own letter (`ri_enabled`): two checks on the referencing
//! table, two actions on the referenced one.

use crate::{Engine, EngineError};

pub(crate) const ROLES: [&str; 3] = ["origin", "replica", "local"];

impl Engine {
    pub(crate) fn replica_session(&self) -> bool {
        self.session_param("session_replication_role") == Some("replica")
    }

    /// Whether a trigger with `tgenabled` = `state` fires now.
    pub(crate) fn fires_now(&self, state: u8) -> bool {
        match state {
            b'A' => true,
            b'O' => !self.replica_session(),
            b'R' => self.replica_session(),
            _ => false,
        }
    }

    /// The keys of `fks` whose check trigger `which` fires now. When one
    /// does not, `table`'s rows in this transaction are not rechecked at
    /// COMMIT either: some were written past their key.
    pub(crate) fn firing_checks(
        &mut self,
        table: &str,
        fks: alloc::vec::Vec<spg_storage::ForeignKeyConstraint>,
        which: usize,
    ) -> alloc::vec::Vec<spg_storage::ForeignKeyConstraint> {
        let (on, off): (alloc::vec::Vec<_>, alloc::vec::Vec<_>) = fks
            .into_iter()
            .partition(|fk| self.fires_now(fk.ri_enabled[which]));
        let key = self
            .active_catalog()
            .get(table)
            .map(|t| t.schema().name.clone());
        if let (false, Some(key)) = (off.is_empty(), key)
            && let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get_mut(&tx))
        {
            st.unchecked_fk_tables.insert(key);
        }
        on
    }
}

pub(crate) fn validate(value: &str) -> Result<(), EngineError> {
    if ROLES.iter().any(|r| r.eq_ignore_ascii_case(value)) {
        return Ok(());
    }
    Err(EngineError::Hinted {
        hint: alloc::format!("HINT:  Available values: {}.", ROLES.join(", ")),
        inner: alloc::boxed::Box::new(EngineError::Unsupported(alloc::format!(
            "invalid value for parameter \"session_replication_role\": \"{value}\""
        ))),
    })
}

/// `pg_settings.enumvals` for the parameters whose values SPG checks.
pub(crate) fn enumvals(name: &str) -> spg_storage::Value<'static> {
    if name.eq_ignore_ascii_case("session_replication_role") {
        return spg_storage::Value::TextArray(
            ROLES
                .iter()
                .map(|r| Some(alloc::string::String::from(*r)))
                .collect(),
        );
    }
    spg_storage::Value::Null
}
