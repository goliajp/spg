//! The built-in functions PostgreSQL 18 takes EXECUTE away from PUBLIC on
//! (`REVOKE EXECUTE … FROM public` in its system functions), and the
//! predefined roles it grants it back to. `lo_import` / `lo_export` are
//! refused where large objects are.

use crate::Engine;

/// Each function, and the predefined roles that may call it besides a
/// superuser, in name order. Read off PostgreSQL 18.6's `pg_proc.proacl`.
const SUPERUSER_FUNCTIONS: &[(&str, &[&str])] = &[
    ("pg_backup_start", &[]),
    ("pg_backup_stop", &[]),
    ("pg_config", &[]),
    ("pg_create_restore_point", &[]),
    ("pg_current_logfile", &["pg_monitor"]),
    ("pg_get_aios", &["pg_read_all_stats"]),
    ("pg_get_backend_memory_contexts", &["pg_read_all_stats"]),
    ("pg_get_shmem_allocations", &["pg_read_all_stats"]),
    ("pg_get_shmem_allocations_numa", &["pg_read_all_stats"]),
    ("pg_hba_file_rules", &[]),
    ("pg_ident_file_mappings", &[]),
    ("pg_log_backend_memory_contexts", &[]),
    ("pg_log_standby_snapshot", &[]),
    ("pg_ls_archive_statusdir", &["pg_monitor"]),
    ("pg_ls_dir", &[]),
    ("pg_ls_logdir", &["pg_monitor"]),
    ("pg_ls_logicalmapdir", &["pg_monitor"]),
    ("pg_ls_logicalsnapdir", &["pg_monitor"]),
    ("pg_ls_replslotdir", &["pg_monitor"]),
    ("pg_ls_summariesdir", &["pg_monitor"]),
    ("pg_ls_tmpdir", &["pg_monitor"]),
    ("pg_ls_waldir", &["pg_monitor"]),
    ("pg_promote", &[]),
    ("pg_read_binary_file", &[]),
    ("pg_read_file", &[]),
    ("pg_reload_conf", &[]),
    ("pg_replication_origin_advance", &[]),
    ("pg_replication_origin_create", &[]),
    ("pg_replication_origin_drop", &[]),
    ("pg_replication_origin_oid", &[]),
    ("pg_replication_origin_progress", &[]),
    ("pg_replication_origin_session_is_setup", &[]),
    ("pg_replication_origin_session_progress", &[]),
    ("pg_replication_origin_session_reset", &[]),
    ("pg_replication_origin_session_setup", &[]),
    ("pg_replication_origin_xact_reset", &[]),
    ("pg_replication_origin_xact_setup", &[]),
    ("pg_rotate_logfile", &[]),
    ("pg_show_all_file_settings", &[]),
    ("pg_show_replication_origin_status", &[]),
    ("pg_stat_file", &[]),
    ("pg_stat_have_stats", &[]),
    ("pg_stat_reset", &[]),
    ("pg_stat_reset_backend_stats", &[]),
    ("pg_stat_reset_replication_slot", &[]),
    ("pg_stat_reset_shared", &[]),
    ("pg_stat_reset_single_function_counters", &[]),
    ("pg_stat_reset_single_table_counters", &[]),
    ("pg_stat_reset_slru", &[]),
    ("pg_stat_reset_subscription_stats", &[]),
    ("pg_switch_wal", &[]),
    ("pg_wal_replay_pause", &[]),
    ("pg_wal_replay_resume", &[]),
];

/// Whether `roles`, no superuser among them, may execute built-in `bare`.
pub(crate) fn builtin_executable_by(
    bare: &str,
    roles: &alloc::collections::BTreeSet<alloc::string::String>,
) -> bool {
    match SUPERUSER_FUNCTIONS.binary_search_by(|(n, _)| (*n).cmp(bare)) {
        Err(_) => true,
        Ok(at) => SUPERUSER_FUNCTIONS[at]
            .1
            .iter()
            .any(|g| roles.iter().any(|r| r.eq_ignore_ascii_case(g))),
    }
}

impl Engine {
    /// PostgreSQL's refusal of a call to built-in `name` the current role
    /// may not execute; `None` for any other function.
    pub(crate) fn builtin_call_denied(&self, name: &str) -> Option<alloc::string::String> {
        let bare = spg_sql::namespace::bare_of(name).to_ascii_lowercase();
        if self.is_superuser() {
            return None;
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        (!builtin_executable_by(&bare, &roles))
            .then(|| alloc::format!("permission denied for function {bare}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_table_is_in_name_order() {
        let names: alloc::vec::Vec<_> = super::SUPERUSER_FUNCTIONS.iter().map(|f| f.0).collect();
        assert!(names.windows(2).all(|w| w[0] < w[1]), "{names:?}");
    }
}
