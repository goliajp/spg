//! `session_replication_role`: which triggers fire in this session.
//!
//! A trigger (table or event) carries one of PostgreSQL's `tgenabled`
//! letters. In a `replica` session only `R` and `A` fire; otherwise only
//! `O` and `A`. Foreign keys are triggers in PostgreSQL that never say
//! `R` or `A`, so a replica session does not enforce them either: no
//! check on the referencing side, no action on the referenced side.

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
