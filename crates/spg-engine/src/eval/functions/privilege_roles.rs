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
    // `public`, spelled so, is the PUBLIC pseudo-role
    let public = role.as_ref() == "public";
    (checkable && !public && !role_known(role, ctx)).then(|| EvalError::TypeMismatch {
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

/// `has_parameter_privilege`: a superuser holds both on any name; anyone
/// else what the parameter's list gives its roles, `public` (or oid 0)
/// being PUBLIC.
pub(crate) fn parameter_privilege(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    let (role, param, words) = match args {
        [param, words] => (current_role_from_ctx(ctx), param, words),
        [Value::Text(r), param, words] => (String::from(r.as_ref()), param, words),
        [r, param, words] => {
            let oid = crate::eval::value_to_text(r).parse::<i64>().unwrap_or(-1);
            let name = match (oid, ctx.engine) {
                (0, _) => Some(String::from("public")),
                (_, Some(e)) => crate::role_directory::RoleDirectory::of(e)
                    .name_of(oid)
                    .map(String::from),
                _ => None,
            };
            let Some(name) = name else {
                return Ok(Value::Null);
            };
            (name, param, words)
        }
        _ => return Ok(Value::Null),
    };
    let mut wanted: Vec<(u16, bool)> = Vec::new();
    for word in crate::eval::value_to_text(words).split(',') {
        let w = word.trim();
        let (bare, grant_option) = match w.to_ascii_uppercase().strip_suffix(" WITH GRANT OPTION") {
            Some(b) => (String::from(b.trim()), true),
            None => (w.to_ascii_uppercase(), false),
        };
        let bit = match bare.as_str() {
            "SET" => spg_storage::priv_bits::SET,
            "ALTER SYSTEM" => spg_storage::priv_bits::ALTER_SYSTEM,
            _ => {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("unrecognized privilege type: \"{w}\""),
                });
            }
        };
        wanted.push((bit, grant_option));
    }
    let superuser = role != "public"
        && (role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
            || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
            || ctx
                .users
                .and_then(|u| u.get(&role))
                .is_some_and(|r| r.superuser));
    let Some(e) = ctx.engine.filter(|_| !superuser) else {
        return Ok(Value::Bool(true));
    };
    let name = crate::eval::value_to_text(param).to_ascii_lowercase();
    let roles = ctx.users.map_or_else(
        || alloc::collections::BTreeSet::from([role.clone()]),
        |u| u.effective_roles(&role),
    );
    let held = e.parameter_privs(&name, &roles);
    let passable = e
        .active_catalog()
        .parameter_acl(&name)
        .map_or(0, |acl| crate::acl::list::grantable(acl, &roles));
    Ok(Value::Bool(wanted.iter().any(|(bit, grant_option)| {
        let have = if *grant_option { passable } else { held };
        have & bit != 0
    })))
}
