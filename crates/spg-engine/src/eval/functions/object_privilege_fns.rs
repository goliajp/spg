//! `has_schema_privilege`, `has_database_privilege` and
//! `has_sequence_privilege`.
//!
//! v7.39 (read01 round 60) — they answer from the real ACLs. PG's defaults
//! are NOT "nobody holds anything": PUBLIC has USAGE on the public schema
//! (but not CREATE — PG 15 revoked that), and CONNECT + TEMPORARY on the
//! database.

use super::*;
use super::{current_role_from_ctx, regclass_name_of};

pub(super) fn apply(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let is_seq = name.eq_ignore_ascii_case("has_sequence_privilege");
    let named_role = args.len() == 3;
    let base = usize::from(named_role);
    let (Some(obj_arg), Some(priv_arg)) = (args.get(base), args.get(base + 1)) else {
        return Ok(Value::Bool(true));
    };
    if matches!(obj_arg, Value::Null) || matches!(priv_arg, Value::Null) {
        return Ok(Value::Null);
    }
    let Value::Text(p) = priv_arg else {
        return Ok(Value::Bool(true));
    };
    let on_schema = name.eq_ignore_ascii_case("has_schema_privilege");
    let valid = if is_seq {
        spg_storage::priv_bits::ALL_SEQUENCE
    } else if on_schema {
        spg_storage::priv_bits::ALL_SCHEMA
    } else {
        spg_storage::priv_bits::ALL_DATABASE
    };
    // 9.2.0 — a comma-separated list holds when any one does.
    let mut bit = 0;
    for word in p.as_ref().split(',') {
        match crate::acl::priv_from_word(word.trim()) {
            Some(b) if b & !valid == 0 => bit |= b,
            _ => {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("unrecognized privilege type: \"{}\"", word.trim()),
                });
            }
        }
    }
    let Some(cat) = ctx.catalog else {
        return Ok(Value::Bool(true));
    };
    let role = match args.first() {
        Some(Value::Text(r)) if named_role => alloc::string::String::from(r.as_ref()),
        _ => current_role_from_ctx(ctx),
    };
    let roles = ctx.users.map_or_else(
        || {
            let mut s = alloc::collections::BTreeSet::new();
            s.insert(role.clone());
            s
        },
        |u| u.effective_roles(&role),
    );
    let held = if is_seq {
        let Some(sname) = regclass_name_of(obj_arg) else {
            return Ok(Value::Bool(true));
        };
        let Some(seq) = cat.sequence(&sname) else {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!("relation \"{sname}\" does not exist"),
            });
        };
        let owner = seq.owner.as_deref().unwrap_or(crate::session::LOGIN_ROLE);
        if roles.iter().any(|r| r.eq_ignore_ascii_case(owner)) {
            spg_storage::priv_bits::ALL_SEQUENCE
        } else {
            let mut h = 0;
            for a in &seq.acl {
                if a.grantee.is_empty() || roles.iter().any(|r| a.grantee.eq_ignore_ascii_case(r)) {
                    h |= a.privs;
                }
            }
            h
        }
    } else if on_schema {
        let Value::Text(schema) = obj_arg else {
            return Ok(Value::Bool(true));
        };
        if !cat.schema_exists(schema.as_ref()) {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!("schema \"{}\" does not exist", schema.as_ref()),
            });
        }
        let superuser = role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
            || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
            || ctx
                .users
                .and_then(|u| u.get(&role))
                .is_some_and(|r| r.superuser);
        if superuser {
            spg_storage::priv_bits::ALL_SCHEMA
        } else {
            crate::schema_acl::schema_privs_of(cat, schema.as_ref(), &roles)
        }
    } else {
        crate::acl::database_privs_of(cat, &roles)
    };
    Ok(Value::Bool(held & bit != 0))
}
