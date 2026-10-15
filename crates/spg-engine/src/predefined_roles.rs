//! What membership in a predefined role gives, as PostgreSQL 18.6 defines
//! it: `pg_read_all_data` reads every table, view and sequence and uses
//! every schema; `pg_write_all_data` inserts, updates and deletes in every
//! table, updates every sequence and uses every schema; row security still
//! applies to both.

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
    /// Whether the session's current role may have `lo_import` / `lo_export`
    /// read or write a server file: a superuser, after any `SET ROLE`, since
    /// EXECUTE on both is revoked from PUBLIC.
    #[must_use]
    pub fn may_use_server_files(&self) -> bool {
        self.is_superuser()
    }
}
