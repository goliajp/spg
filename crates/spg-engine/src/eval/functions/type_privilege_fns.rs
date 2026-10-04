//! `has_type_privilege([role,] type, privilege)`, from the type's ACL.
//!
//! PostgreSQL 18.6, measured: an array type answers for its element type,
//! an OID that names no type answers NULL, and `USAGE WITH GRANT OPTION`
//! asks whether the role may pass USAGE on.

use alloc::collections::BTreeSet;
use alloc::string::String;

use super::current_role_from_ctx;
use super::object_privilege_fns::as_oid;
use super::*;

/// The role a privilege function asks about (its first argument, or the
/// current role), every role it acts as, and whether it is a superuser.
pub(super) fn asked_role(
    args: &[Value<'_>],
    named_role: bool,
    ctx: &EvalContext<'_>,
) -> (String, BTreeSet<String>, bool) {
    let role = match args.first() {
        Some(Value::Text(r)) if named_role => String::from(r.as_ref()),
        _ => current_role_from_ctx(ctx),
    };
    let roles = ctx.users.map_or_else(
        || BTreeSet::from([role.clone()]),
        |u| u.effective_roles(&role),
    );
    let superuser = role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
        || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
        || ctx
            .users
            .and_then(|u| u.get(&role))
            .is_some_and(|r| r.superuser);
    (role, roles, superuser)
}

pub(super) fn type_privilege(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let named_role = args.len() == 3;
    let base = usize::from(named_role);
    let (Some(ty), Some(Value::Text(p))) = (args.get(base), args.get(base + 1)) else {
        return Ok(Value::Null);
    };
    super::object_privilege_fns::written_usage(ty, ctx)?;
    let Some(cat) = ctx.catalog else {
        return Ok(Value::Bool(true));
    };
    let word = p.as_ref().trim();
    let (word, with_grant) = match word.to_ascii_uppercase().strip_suffix(" WITH GRANT OPTION") {
        Some(w) => (String::from(w.trim()), true),
        None => (String::from(word), false),
    };
    if !word.eq_ignore_ascii_case("USAGE") {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("unrecognized privilege type: \"{}\"", p.as_ref()),
        });
    }
    let oid = match ty {
        Value::Null => return Ok(Value::Null),
        v if as_oid(v).is_some() => as_oid(v).unwrap_or(0),
        Value::Text(t) => {
            let mut name = t.as_ref().trim();
            while let Some(e) = name.strip_suffix("[]") {
                name = e.trim_end();
            }
            let key = spg_sql::namespace::key_from_text(name);
            match cat
                .user_type_key(&key)
                .and_then(|k| cat.oid_of(spg_storage::OidClass::Type, &k))
            {
                Some(o) => i64::from(o),
                None => crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
                    .or_else(|| {
                        let elem = name.strip_prefix('_')?;
                        let builtin = alloc::format!("{}[]", elem.to_ascii_lowercase());
                        crate::conversions::regtype_name_to_oid(&builtin).or_else(|| {
                            let k = cat.user_type_key(elem)?;
                            cat.oid_of(spg_storage::OidClass::Type, &k).map(i64::from)
                        })
                    })
                    .ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!("type \"{name}\" does not exist"),
                    })?,
            }
        }
        _ => return Ok(Value::Bool(true)),
    };
    let oid = crate::conversions::array_oid_element(oid).unwrap_or(oid);
    let Some(owner) = owner_of_type(cat, oid) else {
        return Ok(Value::Null);
    };
    let (_, roles, superuser) = asked_role(args, named_role, ctx);
    if superuser {
        return Ok(Value::Bool(true));
    }
    let acl = u32::try_from(oid).ok().and_then(|o| cat.type_acl_of(o));
    let held = if with_grant {
        let is = |g: &str| roles.iter().any(|r| g.eq_ignore_ascii_case(r));
        acl.map_or(0, |a| {
            a.iter()
                .filter(|i| is(&i.grantee))
                .fold(0, |h, i| h | i.grantable)
        })
    } else {
        crate::type_acl::type_privs(acl, &owner, &roles)
    };
    Ok(Value::Bool(held & spg_storage::priv_bits::USAGE != 0))
}

/// The owner of the type with `oid`: a user type's recorded one, the
/// bootstrap superuser for a built-in; `None` for no type.
fn owner_of_type(cat: &spg_storage::Catalog, oid: i64) -> Option<String> {
    let bootstrap = || String::from(crate::session::BOOTSTRAP_ROLE);
    if let Some(key) = u32::try_from(oid)
        .ok()
        .and_then(|o| cat.object_for_oid(spg_storage::OidClass::Type, o))
    {
        return Some(
            crate::ddl::owner_checks::type_owner(cat, key).map_or_else(bootstrap, String::from),
        );
    }
    crate::conversions::regtype_oid_to_name(oid).map(|_| bootstrap())
}
