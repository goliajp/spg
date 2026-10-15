//! What membership in a predefined role gives, as PostgreSQL 18.6 defines
//! it: `pg_read_all_data` reads every table, view and sequence and uses
//! every schema; `pg_write_all_data` inserts, updates and deletes in every
//! table, updates every sequence and uses every schema; row security still
//! applies to both. `pg_maintain` maintains every table (VACUUM, ANALYZE,
//! REINDEX, CLUSTER, REFRESH, LOCK), which otherwise takes MAINTAIN on it,
//! and `pg_checkpoint` may CHECKPOINT.

use alloc::collections::BTreeSet;
use alloc::string::String;

use spg_storage::priv_bits;

use crate::Engine;

fn holds(roles: &BTreeSet<String>, predefined: &str) -> bool {
    roles.iter().any(|r| r.eq_ignore_ascii_case(predefined))
}

/// The table privileges `roles` hold through a predefined role.
pub(crate) fn table_privs(roles: &BTreeSet<String>) -> u16 {
    let mut privs = 0;
    if holds(roles, "pg_read_all_data") {
        privs |= priv_bits::SELECT;
    }
    if holds(roles, "pg_write_all_data") {
        privs |= priv_bits::INSERT | priv_bits::UPDATE | priv_bits::DELETE;
    }
    if holds(roles, "pg_maintain") {
        privs |= priv_bits::MAINTAIN;
    }
    privs
}

/// The sequence privileges `roles` hold through a predefined role.
pub(crate) fn sequence_privs(roles: &BTreeSet<String>) -> u16 {
    let mut privs = 0;
    if holds(roles, "pg_read_all_data") {
        privs |= priv_bits::SELECT;
    }
    if holds(roles, "pg_write_all_data") {
        privs |= priv_bits::UPDATE;
    }
    privs
}

/// The schema privileges `roles` hold through a predefined role.
pub(crate) fn schema_privs(roles: &BTreeSet<String>) -> u16 {
    if holds(roles, "pg_read_all_data") || holds(roles, "pg_write_all_data") {
        priv_bits::USAGE
    } else {
        0
    }
}

impl Engine {
    /// Whether the session's current role may CHECKPOINT.
    #[must_use]
    pub fn may_checkpoint(&self) -> bool {
        let roles = self.effective_users().effective_roles(self.current_role());
        self.is_superuser() || holds(&roles, "pg_checkpoint")
    }

    /// Refuse a relation the session may not maintain, naming it as `kind`;
    /// a missing one is left to the statement.
    pub(crate) fn require_maintain(&self, key: &str, kind: &str) -> Result<(), crate::EngineError> {
        if self.acl_holds(key, priv_bits::MAINTAIN) {
            return Ok(());
        }
        let name = spg_sql::namespace::relname(key);
        Err(crate::EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42501"),
            message: alloc::format!("permission denied for {kind} {name}"),
        })
    }

    /// `LOCK TABLE` takes one of the privileges its mode needs on `table`,
    /// or MAINTAIN.
    pub(crate) fn require_lock_privilege(
        &self,
        table: &str,
        mode: spg_sql::ast::TableLockMode,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::TableLockMode as M;
        let any = match mode {
            M::AccessShare => priv_bits::SELECT,
            M::RowExclusive => {
                priv_bits::INSERT | priv_bits::UPDATE | priv_bits::DELETE | priv_bits::TRUNCATE
            }
            _ => priv_bits::UPDATE | priv_bits::DELETE | priv_bits::TRUNCATE,
        } | priv_bits::MAINTAIN;
        if (0..16).any(|b| any & (1 << b) != 0 && self.acl_holds(table, 1 << b)) {
            Ok(())
        } else {
            Err(crate::acl::table_denied(table))
        }
    }

    /// The tables of `keys` the session may maintain, in `keys`' order, with
    /// PostgreSQL's warning for each one skipped (`verb` is what it was not).
    pub(crate) fn maintainable(
        &mut self,
        keys: alloc::vec::Vec<String>,
        verb: &str,
    ) -> alloc::vec::Vec<String> {
        let mut kept = alloc::vec::Vec::with_capacity(keys.len());
        for key in keys {
            if self.acl_holds(&key, priv_bits::MAINTAIN) {
                kept.push(key);
            } else {
                let name = spg_sql::namespace::relname(&key);
                self.warning(alloc::format!(
                    "permission denied to {verb} \"{name}\", skipping it"
                ));
            }
        }
        kept
    }

    /// Whether the session's current role may have `lo_import` / `lo_export`
    /// read or write a server file: a superuser, after any `SET ROLE`, since
    /// EXECUTE on both is revoked from PUBLIC.
    #[must_use]
    pub fn may_use_server_files(&self) -> bool {
        self.is_superuser()
    }
}
