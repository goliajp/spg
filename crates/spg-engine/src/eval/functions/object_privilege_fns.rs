//! `has_schema_privilege`, `has_database_privilege` and
//! `has_sequence_privilege`.
//!
//! v7.39 (read01 round 60) — they answer from the real ACLs. PG's defaults
//! are NOT "nobody holds anything": PUBLIC has USAGE on the public schema
//! (but not CREATE — PG 15 revoked that), and CONNECT + TEMPORARY on the
//! database.

use super::regclass_name_of;
use super::*;

/// The name a `has_*_privilege` is given is looked up as the current role,
/// through a schema it must be able to use.
pub(super) fn written_usage(obj: &Value<'_>, ctx: &EvalContext<'_>) -> Result<(), EvalError> {
    if let (Value::Text(t), Some(e)) = (obj, ctx.engine)
        && let Some(detail) = e.written_usage_denied(t)
    {
        return Err(EvalError::TypeMismatch { detail });
    }
    Ok(())
}

pub(super) fn apply(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if let Some(answer) = by_oid(name, args, ctx) {
        return answer;
    }
    let is_seq = name.eq_ignore_ascii_case("has_sequence_privilege");
    let named_role = args.len() == 3;
    let base = usize::from(named_role);
    let (Some(obj_arg), Some(priv_arg)) = (args.get(base), args.get(base + 1)) else {
        return Ok(Value::Bool(true));
    };
    if matches!(obj_arg, Value::Null) || matches!(priv_arg, Value::Null) {
        return Ok(Value::Null);
    }
    if is_seq {
        written_usage(obj_arg, ctx)?;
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
    // a superuser holds everything on whatever exists
    let (_, roles, superuser) = super::type_privilege_fns::asked_role(args, named_role, ctx);
    let held = if is_seq {
        let Some(sname) = regclass_name_of(obj_arg) else {
            return Ok(Value::Bool(true));
        };
        let key = spg_sql::namespace::key_from_text(&sname);
        let Some(seq) = cat.sequence(&key) else {
            if cat.get(&key).is_some() {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("\"{sname}\" is not a sequence"),
                });
            }
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!("relation \"{sname}\" does not exist"),
            });
        };
        let owner = seq.owner.as_deref().unwrap_or(crate::session::LOGIN_ROLE);
        if superuser {
            valid
        } else {
            crate::acl::list::held(
                seq.acl.as_deref(),
                crate::acl::list::SEQUENCE,
                owner,
                &roles,
            )
        }
    } else if on_schema {
        let Value::Text(schema) = obj_arg else {
            return Ok(Value::Bool(true));
        };
        if !cat.schema_exists(schema.as_ref())
            && crate::system_catalog::builtin_schema_oid(schema.as_ref()).is_none()
        {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!("schema \"{}\" does not exist", schema.as_ref()),
            });
        }
        if superuser {
            valid
        } else {
            crate::schema_acl::schema_privs_of(cat, schema.as_ref(), &roles)
        }
    } else if let Some(e) = ctx.engine {
        // a database by name or number, which must be there
        let named = match obj_arg {
            Value::Text(n) => Some(n.to_string()),
            v => as_oid(v).and_then(|o| {
                crate::system_catalog::databases(e)
                    .into_iter()
                    .find(|(d, _)| *d == o)
                    .map(|(_, n)| n)
            }),
        };
        let Some(db) = named.filter(|n| crate::system_catalog::database_oid(e, n).is_some()) else {
            return match obj_arg {
                Value::Text(n) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!("database \"{n}\" does not exist"),
                }),
                _ => Ok(Value::Null),
            };
        };
        if superuser {
            valid
        } else {
            e.database_privs_on(&db, &roles)
        }
    } else if superuser {
        valid
    } else {
        crate::acl::database_privs_of(cat, crate::session::BOOTSTRAP_ROLE, &roles)
    };
    Ok(Value::Bool(held & bit != 0))
}

/// A privilege function's object given by OID: the number, when it is one.
pub(super) fn as_oid(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        _ => None,
    }
}

/// `args` with a relation or schema given by OID replaced by the name the
/// check reads; `None` when no such object exists — PostgreSQL answers
/// NULL for an OID that names nothing.
pub(super) fn named_by_oid(
    args: &[Value<'_>],
    at: usize,
    schema: bool,
    ctx: &EvalContext<'_>,
) -> Option<alloc::vec::Vec<Value<'static>>> {
    let oid = as_oid(args.get(at)?)?;
    let cat = ctx.catalog?;
    let name = if schema {
        crate::system_catalog::schema_name_for_oid(cat, oid).filter(|s| cat.schema_exists(s))?
    } else {
        crate::system_catalog::relation_display_for_oid(cat, oid)?
    };
    let mut out: alloc::vec::Vec<Value<'static>> =
        args.iter().map(|v| v.clone().into_owned()).collect();
    out[at] = Value::text(name);
    Some(out)
}

/// Where the object argument of `name` sits in `args`, when it is an OID.
pub(super) fn oid_object_at(name: &str, args: &[Value<'_>]) -> Option<usize> {
    let object_args = if name.eq_ignore_ascii_case("has_column_privilege") {
        3
    } else {
        2
    };
    // Only a well-formed call: the wrong number of arguments is its own
    // error, raised where the call is checked.
    if args.len() != object_args && args.len() != object_args + 1 {
        return None;
    }
    let at = usize::from(args.len() > object_args);
    as_oid(args.get(at)?).map(|_| at)
}

/// `has_function_privilege([role,] function, privilege)`: EXECUTE from the
/// function's ACL; PUBLIC holds it unless revoked.
pub(super) fn function_privilege(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let named_role = args.len() == 3;
    let base = usize::from(named_role);
    let (Some(fn_arg), Some(priv_arg)) = (args.get(base), args.get(base + 1)) else {
        return Ok(Value::Bool(true));
    };
    if matches!(fn_arg, Value::Null) || matches!(priv_arg, Value::Null) {
        return Ok(Value::Null);
    }
    written_usage(fn_arg, ctx)?;
    let Some(cat) = ctx.catalog else {
        return Ok(Value::Bool(true));
    };
    let def = match fn_arg {
        // By OID: no such function answers NULL, as in PostgreSQL.
        v if as_oid(v).is_some() => {
            match as_oid(v).and_then(|o| crate::system_catalog::user_function_for_oid(cat, o)) {
                Some(def) => def,
                None => return Ok(Value::Null),
            }
        }
        Value::Text(fname) => {
            // PG names a function as `f1(int)` — the signature picks
            // the overload. Without one, the name has to be
            // unambiguous.
            let text = fname.as_ref().trim();
            let (bare, sig) = match text.split_once('(') {
                Some((n, rest)) => (n.trim(), Some(rest.trim_end_matches(')'))),
                None => (text, None),
            };
            // `fs.f(int)` names fs's function; a bare name, the path's.
            let written = match bare.split_once('.') {
                Some((schema, name)) => spg_sql::namespace::qualified_key(schema, name),
                None => alloc::string::String::from(bare),
            };
            let types: Option<Vec<alloc::string::String>> = sig.map(|t| {
                t.split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(alloc::string::String::from)
                    .collect()
            });
            let found = cat.routines_on_path(&written, types.as_deref());
            if found.is_empty()
                && let Some(e) = ctx.engine
                && let Ok(Some(key)) = e.aggregate_for_grant(&written, types.as_deref())
            {
                let (_, roles, _) = super::type_privilege_fns::asked_role(args, named_role, ctx);
                let held =
                    execute_bit(priv_arg)?.is_none_or(|b| e.aggregate_privs(&key, &roles) & b != 0);
                return Ok(Value::Bool(held));
            }
            let [def] = found.as_slice() else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("function {} does not exist", fname.as_ref()),
                });
            };
            *def
        }
        _ => return Ok(Value::Bool(true)),
    };
    let (_, roles, _) = super::type_privilege_fns::asked_role(args, named_role, ctx);
    let held =
        execute_bit(priv_arg)?.is_none_or(|b| crate::acl::function_privs(def, &roles) & b != 0);
    Ok(Value::Bool(held))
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

/// An object given by OID asks about the object that OID names; `None`
/// when the object argument is not an OID.
pub(super) fn by_oid(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if name.eq_ignore_ascii_case("has_database_privilege") {
        return None;
    }
    let at = oid_object_at(name, args)?;
    let schema = name.eq_ignore_ascii_case("has_schema_privilege");
    Some(match named_by_oid(args, at, schema, ctx) {
        Some(named) => super::apply_function_dispatch(name, &named, ctx),
        None => Ok(Value::Null),
    })
}
