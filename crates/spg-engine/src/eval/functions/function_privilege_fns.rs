//! `has_function_privilege`: a user function by its ACL, an aggregate by
//! its own, a built-in by the list its database keeps or, with none, by
//! whether PostgreSQL takes EXECUTE from PUBLIC on it; the text names one
//! overload exactly, as a `regprocedure` does.

use super::object_privilege_fns::{as_oid, written_usage};
use super::*;

/// `has_function_privilege([role,] function, privilege)`: EXECUTE from the
/// function's ACL; PUBLIC holds it unless revoked.
pub(super) fn function_privilege(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    enum Called<'a> {
        User(&'a spg_storage::FunctionDef),
        Builtin(u32, &'static str),
    }
    let base = usize::from(args.len() == 3);
    let (Some(fn_arg), Some(priv_arg)) = (args.get(base), args.get(base + 1)) else {
        return Ok(Value::Bool(true));
    };
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    written_usage(fn_arg, ctx)?;
    let Some(cat) = ctx.catalog else {
        return Ok(Value::Bool(true));
    };
    let called = match fn_arg {
        // By OID: no such function answers NULL, as in PostgreSQL.
        v if as_oid(v).is_some() => {
            let oid = as_oid(v).unwrap_or(0);
            match crate::system_catalog::user_function_for_oid(cat, oid) {
                Some(def) => Called::User(def),
                None => match crate::system_catalog::builtin_routines().find(|p| p.0 == oid) {
                    Some(p) => Called::Builtin(u32::try_from(p.0).unwrap_or(0), p.1),
                    None => return Ok(Value::Null),
                },
            }
        }
        Value::Text(fname) => {
            // the text is a regprocedure: `f1(int)`, the signature picking
            // the overload
            let text = fname.as_ref().trim();
            let Some((bare, rest)) = text.split_once('(') else {
                return Err(EvalError::Raised {
                    sqlstate: "22P02".into(),
                    message: "expected a left parenthesis".into(),
                });
            };
            let bare = bare.trim();
            // `fs.f(int)` names fs's function; a bare name, the path's.
            let written = match bare.split_once('.') {
                Some((schema, name)) => spg_sql::namespace::qualified_key(schema, name),
                None => alloc::string::String::from(bare),
            };
            let types: Vec<alloc::string::String> = rest
                .trim_end_matches(')')
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(alloc::string::String::from)
                .collect();
            let found = cat.routines_on_path(&written, Some(&types));
            if found.is_empty()
                && let Some(e) = ctx.engine
                && let Ok(Some(key)) = e.aggregate_for_grant(&written, Some(&types))
            {
                let (_, roles, _) = super::type_privilege_fns::asked_role(args, base == 1, ctx);
                let held =
                    execute_bit(priv_arg)?.is_none_or(|b| e.aggregate_privs(&key, &roles) & b != 0);
                return Ok(Value::Bool(held));
            }
            match found.as_slice() {
                [def] => Called::User(def),
                _ => builtin_by_signature(bare, &types)
                    .map(|(oid, name)| Called::Builtin(oid, name))
                    .ok_or_else(|| EvalError::Raised {
                        sqlstate: "42883".into(),
                        message: alloc::format!("function \"{text}\" does not exist"),
                    })?,
            }
        }
        _ => return Ok(Value::Bool(true)),
    };
    let wanted =
        super::privilege_roles::asked_privileges(priv_arg, spg_storage::priv_bits::EXECUTE)?;
    let Some(role) = super::privilege_roles::asked_role_of(args, 3, ctx) else {
        return Ok(Value::Null);
    };
    let roles = ctx.users.map_or_else(
        || alloc::collections::BTreeSet::from([role.clone()]),
        |u| u.effective_roles(&role),
    );
    let all = spg_storage::priv_bits::EXECUTE;
    if super::privilege_roles::role_superuser(&role, ctx) {
        return Ok(Value::Bool(true));
    }
    let (held, passable) = match called {
        Called::User(def) => {
            let owner = def.owner.as_deref().unwrap_or(crate::session::LOGIN_ROLE);
            let passable = match def.acl.as_deref() {
                Some(acl) => crate::acl::list::grantable(acl, &roles),
                None if roles.iter().any(|r| r.eq_ignore_ascii_case(owner)) => all,
                None => 0,
            };
            (crate::acl::function_privs(def, &roles), passable)
        }
        Called::Builtin(oid, name) => match ctx.engine {
            Some(e) => (
                e.builtin_privs(oid, name, &roles),
                e.builtin_grantable(oid, name, &roles),
            ),
            None => {
                let can = crate::acl::builtin_functions::builtin_executable_by(name, &roles);
                (if can { all } else { 0 }, 0)
            }
        },
    };
    Ok(Value::Bool(wanted.iter().any(|(bit, grant_option)| {
        let have = if *grant_option { passable } else { held };
        have & bit != 0
    })))
}

/// The built-in `bare(types)` names, matched on its exact argument types.
fn builtin_by_signature(
    bare: &str,
    types: &[alloc::string::String],
) -> Option<(u32, &'static str)> {
    let bare = bare
        .strip_prefix("pg_catalog.")
        .unwrap_or(bare)
        .to_ascii_lowercase();
    let oids: Option<Vec<u32>> = types
        .iter()
        .map(|t| crate::conversions::regtype_name_to_oid(t).and_then(|o| u32::try_from(o).ok()))
        .collect();
    let oids = oids?;
    crate::system_catalog::builtin_routines()
        .find(|p| p.1 == bare && p.3 == oids.as_slice())
        .map(|p| (u32::try_from(p.0).unwrap_or(0), p.1))
}

/// The privilege word asked of a function, as its bit; `None` for a word
/// that is not text, which is answered yes.
fn execute_bit(priv_arg: &Value<'_>) -> Result<Option<u16>, EvalError> {
    let Value::Text(p) = priv_arg else {
        return Ok(None);
    };
    crate::acl::priv_from_word(p.as_ref())
        .map(Some)
        .ok_or_else(|| EvalError::TypeMismatch {
            detail: alloc::format!("unrecognized privilege type: \"{}\"", p.as_ref()),
        })
}
