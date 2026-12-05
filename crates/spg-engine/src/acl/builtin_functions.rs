//! The built-in functions PostgreSQL 18 takes EXECUTE away from PUBLIC on
//! (`REVOKE EXECUTE … FROM public` in its system functions), and the
//! predefined roles it grants it back to. A database's own GRANT or REVOKE on a
//! built-in replaces this default there; a call is checked against the
//! overload its arguments reach.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, Value, priv_bits};

use crate::Engine;

/// Each function, and the predefined roles that may call it besides a
/// superuser, in name order. Read off PostgreSQL 18.6's `pg_proc.proacl`.
const SUPERUSER_FUNCTIONS: &[(&str, &[&str])] = &[
    ("lo_export", &[]),
    ("lo_import", &[]),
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

/// The list built-in `bare` starts with in a database, owned by `owner`.
pub(crate) fn builtin_default_acl(bare: &str, owner: &str) -> Vec<AclItem> {
    let item = |grantee: &str| AclItem {
        grantee: String::from(grantee),
        privs: priv_bits::EXECUTE,
        grantable: 0,
        grantor: String::from(owner),
    };
    match SUPERUSER_FUNCTIONS.binary_search_by(|(n, _)| (*n).cmp(bare)) {
        Ok(at) => core::iter::once(owner)
            .chain(SUPERUSER_FUNCTIONS[at].1.iter().copied())
            .map(item)
            .collect(),
        Err(_) => super::list::FUNCTION.list(owner),
    }
}

/// `pg_init_privs` of the built-ins PostgreSQL takes EXECUTE from PUBLIC
/// on: each one's oid and the list it starts with, which its `proacl`
/// shows until a GRANT changes it.
pub(crate) fn initial_function_acls(owner: &str) -> Vec<(i64, String)> {
    let revoked = |name: &str| {
        SUPERUSER_FUNCTIONS
            .binary_search_by(|(n, _)| (*n).cmp(name))
            .is_ok()
    };
    crate::system_catalog::builtin_routines()
        .filter(|p| revoked(p.1))
        .filter_map(|p| {
            Some((
                p.0,
                super::render_acl_list(&builtin_default_acl(p.1, owner))?,
            ))
        })
        .collect()
}

/// `pg_proc.proacl` of built-in `oid`: the database's own list, or for a
/// function PostgreSQL takes EXECUTE from PUBLIC on, its default; NULL for
/// the others' default.
pub(crate) fn builtin_proacl(
    cat: &spg_storage::Catalog,
    oid: i64,
    bare: &str,
    roles: &crate::role_directory::RoleDirectory,
) -> Option<Vec<AclItem>> {
    let oid32 = u32::try_from(oid).ok()?;
    if let Some(acl) = cat.object_acl_of(b'f', oid32) {
        return Some(acl.to_vec());
    }
    (SUPERUSER_FUNCTIONS
        .binary_search_by(|(n, _)| (*n).cmp(bare))
        .is_ok())
    .then(|| builtin_default_acl(bare, roles.owner_name(None)))
}

/// The overloads of built-in `bare` a call with `args` reaches: those its
/// argument types match exactly, else those a polymorphic parameter
/// takes them in, else every one of that many arguments. Without the
/// values (`None`), those of `arity` arguments no polymorphic parameter
/// takes, as a call of a column or a literal reaches, else every one.
fn reached(bare: &str, arity: usize, args: Option<&[Value<'_>]>) -> Vec<u32> {
    const POLYMORPHIC: [u32; 10] = [2276, 2277, 2283, 2776, 3500, 3831, 4537, 5077, 5078, 5079];
    let all: Vec<(u32, &[u32])> = crate::system_catalog::builtin_routines()
        .filter(|p| p.1 == bare && p.3.len() == arity)
        .filter_map(|p| Some((u32::try_from(p.0).ok()?, p.3)))
        .collect();
    let Some(args) = args else {
        let plain = |t: &&(u32, &[u32])| !t.1.iter().any(|t| POLYMORPHIC.contains(t));
        let some: Vec<u32> = all.iter().filter(plain).map(|(o, _)| *o).collect();
        if some.is_empty() {
            return all.into_iter().map(|(oid, _)| oid).collect();
        }
        return some;
    };
    let given: Vec<Option<u32>> = args.iter().map(value_type).collect();
    let fits = |types: &[u32], loose: bool| {
        types.iter().zip(&given).all(|(t, g)| match g {
            Some(g) => t == g || (loose && POLYMORPHIC.contains(t)),
            None => true,
        })
    };
    for loose in [false, true] {
        let some: Vec<u32> = (all.iter())
            .filter(|(_, t)| fits(t, loose))
            .map(|(o, _)| *o)
            .collect();
        if !some.is_empty() {
            return some;
        }
    }
    all.into_iter().map(|(oid, _)| oid).collect()
}

/// A value's type as PostgreSQL numbers it; `None` for a NULL.
fn value_type(v: &Value<'_>) -> Option<u32> {
    let name = crate::conversions::pg_type_name_for_error(v.data_type()?);
    crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
        .and_then(|o| u32::try_from(o).ok())
}

impl Engine {
    /// PostgreSQL's refusal of a call to built-in `name` with `arity`
    /// arguments the current role may not execute; `None` for any other
    /// function. With the argument values, refused when the overload they
    /// reach is; without, when every one [`reached`] gives is.
    pub(crate) fn builtin_call_denied(
        &self,
        name: &str,
        arity: usize,
        args: Option<&[Value<'_>]>,
    ) -> Option<String> {
        let bare = spg_sql::namespace::bare_of(name);
        let bare: alloc::borrow::Cow<'_, str> = if bare.bytes().any(|b| b.is_ascii_uppercase()) {
            alloc::borrow::Cow::Owned(bare.to_ascii_lowercase())
        } else {
            alloc::borrow::Cow::Borrowed(bare)
        };
        // nothing can refuse a built-in no list names and PG leaves to PUBLIC
        let listed = SUPERUSER_FUNCTIONS
            .binary_search_by(|(n, _)| (*n).cmp(&*bare))
            .is_ok();
        if !listed && !self.active_catalog().has_builtin_acls() {
            return None;
        }
        crate::bump_counter!(crate::cost_counters::BUILTIN_ACL_CHECKS);
        if self.is_superuser() {
            return None;
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        let denied = if self.active_catalog().has_builtin_function_acl(&bare) {
            let shut =
                |oid: &u32| self.builtin_privs(*oid, &bare, &roles) & priv_bits::EXECUTE == 0;
            let overloads = reached(&bare, arity, args);
            match args {
                Some(_) => overloads.iter().any(shut),
                None => !overloads.is_empty() && overloads.iter().all(shut),
            }
        } else {
            !builtin_executable_by(&bare, &roles)
        };
        denied.then(|| alloc::format!("permission denied for function {bare}"))
    }
}

/// Whether `e` calls a built-in some role may be refused in this database,
/// which a step compiled for it would answer without asking. An operator
/// lowered onto a function is not a call of it.
pub(crate) fn refusable(e: &spg_sql::ast::Expr, ctx: &crate::eval::EvalContext<'_>) -> bool {
    use spg_sql::ast::{CallSyntax, Expr};
    let (Expr::FunctionCall { name, syntax, .. }, Some(eng)) = (e, ctx.engine) else {
        return false;
    };
    if matches!(syntax, CallSyntax::Operator | CallSyntax::NegatedOperator) {
        return false;
    }
    let cat = eng.active_catalog();
    let bare = spg_sql::namespace::bare_of(name).to_ascii_lowercase();
    SUPERUSER_FUNCTIONS
        .binary_search_by(|(n, _)| (*n).cmp(&*bare))
        .is_ok()
        || (cat.has_builtin_acls() && cat.has_builtin_function_acl(&bare))
}

/// The refusal of built-in `name` applied to `args`, for every path that
/// answers a built-in call, whichever way it computes the answer.
pub(crate) fn refuse_call(
    name: &str,
    args: &[Value<'_>],
    ctx: &crate::eval::EvalContext<'_>,
) -> Result<(), crate::eval::EvalError> {
    let detail = ctx
        .engine
        .and_then(|eng| eng.builtin_call_denied(name, args.len(), Some(args)));
    detail.map_or(Ok(()), |detail| {
        Err(crate::eval::EvalError::TypeMismatch { detail })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_table_is_in_name_order() {
        let names: alloc::vec::Vec<_> = super::SUPERUSER_FUNCTIONS.iter().map(|f| f.0).collect();
        assert!(names.windows(2).all(|w| w[0] < w[1]), "{names:?}");
    }
}
