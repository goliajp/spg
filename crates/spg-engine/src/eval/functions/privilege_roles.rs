//! The roles the `has_*_privilege` functions name, and what a system
//! relation grants.

use super::*;

/// Whether a role of exactly this name exists, as `pg_roles` lists them:
/// the role directory, the user store, and the predefined roles.
pub(crate) fn role_known(name: &str, ctx: &EvalContext<'_>) -> bool {
    ctx.engine
        .map(crate::role_directory::RoleDirectory::of)
        .is_some_and(|d| d.entries().iter().any(|e| e.name == name))
        || ctx.users.is_some_and(|u| u.contains(name))
        || (crate::role_directory::predefined_role(name)
            && !name.bytes().any(|b| b.is_ascii_uppercase()))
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

/// The role a privilege function asks about: its first argument when there
/// are `full` of them (a name, `public`, or an oid, 0 being PUBLIC), else
/// the current role; `None` for an oid no role has.
pub(crate) fn asked_role_of(
    args: &[Value<'_>],
    full: usize,
    ctx: &EvalContext<'_>,
) -> Option<String> {
    match args.first().filter(|_| args.len() == full) {
        None => Some(current_role_from_ctx(ctx)),
        Some(Value::Text(r)) => Some(String::from(r.as_ref())),
        Some(r) => match crate::eval::value_to_text(r).parse::<i64>().ok()? {
            0 => Some(String::from("public")),
            oid => ctx.engine.and_then(|e| {
                crate::role_directory::RoleDirectory::of(e)
                    .name_of(oid)
                    .map(String::from)
            }),
        },
    }
}

/// Whether `role` is a superuser; PUBLIC is not.
pub(crate) fn role_superuser(role: &str, ctx: &EvalContext<'_>) -> bool {
    role != "public"
        && (role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
            || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
            || ctx
                .users
                .and_then(|u| u.get(role))
                .is_some_and(|r| r.superuser))
}

/// The privileges a comma-separated `words` asks for, each with whether
/// it asks WITH GRANT OPTION; a word outside `valid` is refused.
pub(crate) fn asked_privileges(
    words: &Value<'_>,
    valid: u16,
) -> Result<Vec<(u16, bool)>, EvalError> {
    let mut wanted = Vec::new();
    for word in crate::eval::value_to_text(words).split(',') {
        let w = word.trim();
        let upper = w.to_ascii_uppercase();
        let (bare, grant_option) = match upper.strip_suffix(" WITH GRANT OPTION") {
            Some(b) => (b.trim(), true),
            None => (upper.as_str(), false),
        };
        match crate::acl::priv_from_word(bare) {
            Some(bit) if bit & valid != 0 => wanted.push((bit, grant_option)),
            _ => {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("unrecognized privilege type: \"{w}\""),
                });
            }
        }
    }
    Ok(wanted)
}

/// Whether any asked privilege is held, or held passably for WITH GRANT OPTION.
fn holds(wanted: &[(u16, bool)], held: u16, passable: u16) -> bool {
    wanted.iter().any(|(bit, grant_option)| {
        let have = if *grant_option { passable } else { held };
        have & bit != 0
    })
}

fn effective_roles(role: &str, ctx: &EvalContext<'_>) -> alloc::collections::BTreeSet<String> {
    ctx.users.map_or_else(
        || alloc::collections::BTreeSet::from([String::from(role)]),
        |u| u.effective_roles(role),
    )
}

/// `has_parameter_privilege`: a superuser holds both on any name; anyone
/// else what the parameter's list gives its roles.
pub(crate) fn parameter_privilege(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    let (Some(param), Some(words)) = (args.get(args.len().wrapping_sub(2)), args.last()) else {
        return Ok(Value::Null);
    };
    let wanted = asked_privileges(words, spg_storage::priv_bits::ALL_PARAMETER)?;
    let Some(role) = asked_role_of(args, 3, ctx) else {
        return Ok(Value::Null);
    };
    let Some(e) = ctx.engine.filter(|_| !role_superuser(&role, ctx)) else {
        return Ok(Value::Bool(true));
    };
    let name = crate::eval::value_to_text(param).to_ascii_lowercase();
    let roles = effective_roles(&role, ctx);
    let held = e.parameter_privs(&name, &roles);
    let passable = e
        .active_catalog()
        .parameter_acl(&name)
        .map_or(0, |acl| crate::acl::list::grantable(acl, &roles));
    Ok(Value::Bool(holds(&wanted, held, passable)))
}

/// `has_language_privilege`, `has_tablespace_privilege`,
/// `has_foreign_data_wrapper_privilege` and `has_server_privilege`. A name
/// that does not exist is refused; an oid that names nothing is NULL,
/// except to a superuser, who holds everything.
pub(crate) fn builtin_object_privilege(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    use crate::builtin_object_acls::{Class, LANGUAGE, TABLESPACE};
    let class = match name {
        "has_language_privilege" => Class::Language,
        "has_tablespace_privilege" => Class::Tablespace,
        "has_foreign_data_wrapper_privilege" => Class::ForeignDataWrapper,
        _ => Class::ForeignServer,
    };
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    let (Some(obj), Some(words)) = (args.get(args.len().wrapping_sub(2)), args.last()) else {
        return Ok(Value::Null);
    };
    // the object is looked up before the words are read
    let oid = match obj {
        Value::Text(n) => Some(class.oid_of(n.as_ref()).map_err(|e| match e {
            crate::EngineError::Raised { sqlstate, message } => {
                EvalError::Raised { sqlstate, message }
            }
            other => EvalError::TypeMismatch {
                detail: alloc::format!("{other}"),
            },
        })?),
        v => crate::eval::value_to_text(v)
            .parse::<u32>()
            .ok()
            .filter(|o| match class {
                Class::Language => [12, 13, 14, 13647].contains(o),
                Class::Tablespace => [1663, 1664].contains(o),
                _ => false,
            }),
    };
    let wanted = asked_privileges(words, class.all())?;
    let Some(role) = asked_role_of(args, 3, ctx) else {
        return Ok(Value::Null);
    };
    if role_superuser(&role, ctx) {
        return Ok(Value::Bool(true));
    }
    let Some(oid) = oid else {
        return Ok(Value::Null);
    };
    let defaults = if class == Class::Tablespace {
        TABLESPACE
    } else {
        LANGUAGE
    };
    let roles = effective_roles(&role, ctx);
    let (acl, owner) = match ctx.engine {
        Some(e) => (e.builtin_object_acl(class, oid), e.builtin_object_owner()),
        None => (None, String::from(crate::session::BOOTSTRAP_ROLE)),
    };
    let held = crate::acl::list::held(acl, defaults, &owner, &roles);
    let passable = acl.map_or(0, |a| crate::acl::list::grantable(a, &roles));
    Ok(Value::Bool(holds(&wanted, held, passable)))
}

/// `has_largeobject_privilege`: NULL for a large object that does not
/// exist, whoever asks; a superuser holds SELECT and UPDATE on the rest.
pub(crate) fn large_object_privilege(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    let (Some(lo), Some(words)) = (args.get(args.len().wrapping_sub(2)), args.last()) else {
        return Ok(Value::Null);
    };
    let wanted = asked_privileges(
        words,
        spg_storage::priv_bits::SELECT | spg_storage::priv_bits::UPDATE,
    )?;
    let oid = crate::eval::value_to_text(lo).parse::<u32>().ok();
    let Some((e, oid)) = ctx
        .engine
        .zip(oid)
        .filter(|(e, oid)| e.active_catalog().large_object(*oid).is_some())
    else {
        return Ok(Value::Null);
    };
    let Some(role) = asked_role_of(args, 3, ctx) else {
        return Ok(Value::Null);
    };
    if role_superuser(&role, ctx) {
        return Ok(Value::Bool(true));
    }
    let roles = effective_roles(&role, ctx);
    let acl = e.large_object_acl(oid);
    let owner = e.large_object_owner(oid);
    let held = crate::acl::list::held(acl, crate::acl::list::LARGE_OBJECT, &owner, &roles);
    let passable = acl.map_or(0, |a| crate::acl::list::grantable(a, &roles));
    Ok(Value::Bool(holds(&wanted, held, passable)))
}
