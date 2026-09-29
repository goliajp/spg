//! A call to a user-defined function.

use super::*;

/// The value of calling `name` when it names a user-defined function the
/// caller may execute; `None` when it names none.
///
/// v7.39 (read01 round 61) — a USER-DEFINED function. `CREATE
/// FUNCTION` has stored one since v7.12.4, but only TRIGGERS ever
/// invoked it: calling `f1(1)` from an expression answered "unknown
/// function". The scalar call surface `ReturnTarget::Expr`'s own doc
/// comment promised ("reserved for the scalar UDF surface") is here.
///
/// It lives in eval, not the engine, because `EvalContext` already
/// carries the catalog — so a body that calls another function
/// recurses through this very path, and a per-row call
/// (`SELECT f1(a) FROM t`) works with no engine round-trip.
pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    if let Some(cat) = ctx.catalog
        && let Some(def) = resolve_overload(cat, name, args)?
    {
        // v7.39 (read01 round 61) — EXECUTE. PG grants it to PUBLIC by
        // default, so this only ever bites after a REVOKE … FROM PUBLIC.
        let role = current_role_from_ctx(ctx);
        let roles = ctx.users.map_or_else(
            || {
                let mut s = alloc::collections::BTreeSet::new();
                s.insert(role.clone());
                s
            },
            |u| u.effective_roles(&role),
        );
        let superuser = role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
            || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
            || ctx
                .users
                .and_then(|u| u.get(&role))
                .is_some_and(|r| r.superuser);
        if !superuser
            && crate::acl::function_privs(def, &roles) & spg_storage::priv_bits::EXECUTE == 0
        {
            return Err(EvalError::TypeMismatch {
                detail: format!(
                    "permission denied for function {}",
                    spg_sql::namespace::bare_of(&def.name)
                ),
            });
        }
        return call_user_function(def, args, ctx).map(Some);
    }
    // A qualified call no function in that schema answers is a built-in's
    // when the schema is one built-ins are reached through: `public`, or
    // an extension's — pg_dump writes `public.uuid_generate_v4()`.
    if spg_sql::namespace::is_qualified(name) {
        let schema = spg_sql::namespace::schema_of(name);
        if ctx
            .catalog
            .is_some_and(|c| c.schema_reaches_builtins(schema))
        {
            return apply_function_lower(spg_sql::namespace::bare_of(name), args, ctx).map(Some);
        }
    }
    Ok(None)
}

/// v7.39 (read01 round 62) — pick the OVERLOAD a call means. PG keys a function
/// by name + argument types; SPG used to key by name alone, so a second
/// `CREATE FUNCTION f(text)` was an "already exists" error, and — worse — a call
/// to `f('hi')` silently ran `f(int)` and answered `int:hi`.
///
/// The rule: among the overloads of that name with the right arity, an exact
/// argument-type match wins. If there is exactly one candidate of that arity it
/// is taken (PG would coerce the arguments to fit, and this is where SPG's
/// implicit coercion happens too). Otherwise the call names no function that
/// exists, and says so.
pub(super) fn resolve_overload<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
    args: &[Value<'_>],
) -> Result<Option<&'c spg_storage::FunctionDef>, EvalError> {
    let all = cat.functions_on_path(name);
    if all.is_empty() {
        return Ok(None);
    }
    let by_arity: Vec<&spg_storage::FunctionDef> = all
        .iter()
        .copied()
        .filter(|f| {
            let input = spg_storage::signature::input_args(&f.args_repr);
            spg_storage::function_arg_types(&input).len() == args.len()
        })
        .collect();
    if by_arity.len() == 1 {
        return Ok(Some(by_arity[0]));
    }
    if !by_arity.is_empty() {
        // An exact type match decides between same-arity overloads.
        for f in &by_arity {
            let declared =
                spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr));
            let exact = declared.iter().zip(args).all(|(d, v)| {
                crate::conversions::type_name_to_data_type(d)
                    .is_some_and(|dt| v.data_type() == Some(dt))
            });
            if exact {
                return Ok(Some(f));
            }
        }
    }
    // No overload of that name accepts these arguments — PG's wording.
    let sig: Vec<&str> = args
        .iter()
        .map(|v| {
            v.data_type()
                .and_then(crate::eval::pg_typeof_name_for_datatype)
                .unwrap_or("unknown")
        })
        .collect();
    Err(EvalError::TypeMismatch {
        detail: format!(
            "function {}({}) does not exist",
            spg_sql::namespace::display_key(name),
            sig.join(", ")
        ),
    })
}
