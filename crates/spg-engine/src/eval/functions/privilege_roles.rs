//! The roles the `has_*_privilege` functions name, and what a system
//! relation grants.

use super::*;

/// Whether a role of this name exists, as `pg_roles` lists them: the
/// role directory, the user store, and the predefined roles.
pub(crate) fn role_known(name: &str, ctx: &EvalContext<'_>) -> bool {
    ctx.engine
        .map(crate::role_directory::RoleDirectory::of)
        .is_some_and(|d| {
            d.entries()
                .iter()
                .any(|e| e.name.eq_ignore_ascii_case(name))
        })
        || ctx.users.is_some_and(|u| u.contains(name))
        || crate::role_directory::predefined_role(name)
}

/// The refusal of a `has_*_privilege` call that names a role which does
/// not exist (an OID that names none answers `false` instead).
pub(crate) fn missing_role(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Option<EvalError> {
    let full = if name == "has_column_privilege" { 4 } else { 3 };
    let (true, Value::Text(role)) = (args.len() == full, args.first()?) else {
        return None;
    };
    let checkable = ctx.engine.is_some() || ctx.users.is_some();
    (checkable && !role_known(role, ctx)).then(|| EvalError::TypeMismatch {
        detail: alloc::format!("role \"{role}\" does not exist"),
    })
}

/// A system relation's privilege: every one for a superuser, SELECT for
/// anyone else (PostgreSQL grants it to PUBLIC).
pub(crate) fn system_relation_privilege(
    args: &[Value<'_>],
    bit: u16,
    ctx: &EvalContext<'_>,
) -> bool {
    let role = match (args.len(), args.first()) {
        (3, Some(Value::Text(r))) => alloc::string::String::from(r.as_ref()),
        _ => current_role_from_ctx(ctx),
    };
    let superuser = role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
        || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
        || ctx
            .users
            .and_then(|u| u.get(&role))
            .is_some_and(|r| r.superuser);
    superuser || bit == spg_storage::priv_bits::SELECT
}
