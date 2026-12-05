//! What membership in a predefined role gives, as PostgreSQL 18.6 defines
//! it: `pg_read_all_data` reads every table, view and sequence and uses
//! every schema; `pg_write_all_data` inserts, updates and deletes in every
//! table, updates every sequence and uses every schema; row security still
//! applies to both. `pg_maintain` maintains every table (VACUUM, ANALYZE,
//! REINDEX, CLUSTER, REFRESH, LOCK), which otherwise takes MAINTAIN on it,
//! and `pg_checkpoint` may CHECKPOINT. The settings that name server files
//! or libraries are a superuser's, a `pg_read_all_settings` or `pg_monitor`
//! member's, to examine.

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

/// The settings only a superuser or a `pg_read_all_settings` member may
/// examine, as PostgreSQL 18.6 lists them.
const SUPERUSER_ONLY_SETTINGS: &[&str] = &[
    "config_file",
    "data_directory",
    "dynamic_library_path",
    "extension_control_path",
    "external_pid_file",
    "hba_file",
    "ident_file",
    "jit_provider",
    "krb_server_keyfile",
    "log_directory",
    "log_filename",
    "oauth_validator_libraries",
    "output_plugin_libraries",
    "primary_conninfo",
    "session_preload_libraries",
    "shared_preload_libraries",
    "ssl_ciphers",
    "ssl_dh_params_file",
    "ssl_groups",
    "ssl_max_protocol_version",
    "ssl_min_protocol_version",
    "ssl_passphrase_command",
    "ssl_tls13_ciphers",
    "unix_socket_directories",
];

impl Engine {
    /// Whether the session's current role may examine setting `name`.
    pub(crate) fn may_read_setting(&self, name: &str) -> bool {
        if !SUPERUSER_ONLY_SETTINGS
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
            || self.is_superuser()
        {
            return true;
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        holds(&roles, "pg_read_all_settings") || holds(&roles, "pg_monitor")
    }

    /// PostgreSQL's refusal to show setting `name` to a role that may not examine it.
    pub(crate) fn require_setting_readable(&self, name: &str) -> Result<(), crate::EngineError> {
        if self.may_read_setting(name) {
            return Ok(());
        }
        Err(crate::EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42501"),
            message: alloc::format!(
                "permission denied to examine \"{}\"\nDETAIL:  Only roles with privileges of the \
                 \"pg_read_all_settings\" role may examine this parameter.",
                name.to_ascii_lowercase()
            ),
        })
    }

    /// Whether the session's current role may read every session's and
    /// recovery's statement text: a superuser, or a role with the privileges
    /// of `pg_read_all_stats` (`pg_monitor` is a member of it).
    pub(crate) fn may_read_all_stats(&self) -> bool {
        let roles = self.effective_users().effective_roles(self.current_role());
        self.is_superuser() || holds(&roles, "pg_read_all_stats") || holds(&roles, "pg_monitor")
    }

    /// Whether the session's current role may see what a session or
    /// statement of a given role ran, as `pg_stat_activity` decides it: it
    /// may read all statistics, or it holds that role's privileges (itself,
    /// or a role it is an inheriting member of).
    pub(crate) fn stats_reader(&self) -> impl Fn(&str) -> bool + use<> {
        let all = self.may_read_all_stats();
        let roles = self.effective_users().effective_roles(self.current_role());
        move |role| all || holds(&roles, role)
    }

    /// Whether the session's current role holds the privileges of the
    /// predefined role `predefined`.
    pub(crate) fn holds_predefined_role(&self, predefined: &str) -> bool {
        let roles = self.effective_users().effective_roles(self.current_role());
        holds(&roles, predefined)
    }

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
