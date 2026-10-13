//! A call to a user-defined function.

use super::*;
use crate::eval::NO_FUNCTION_HINT;

/// The value of calling `name` when it names a user-defined function the
/// caller may execute; `None` when it names none.
pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    call_as(name, args, ctx, false)
}

/// A call written `f(…, VARIADIC arr)` of a user function whose last
/// parameter is VARIADIC: the array passes as that argument, as it is.
/// `None` when no such function has the name.
pub(crate) fn user_variadic(
    name: &str,
    args: &[spg_sql::ast::Expr],
    row: &spg_storage::Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let Some(cat) = ctx.catalog else {
        return Ok(None);
    };
    if !cat
        .functions_on_path(name)
        .iter()
        .any(|f| crate::routine_defaults::variadic(f))
    {
        return Ok(None);
    }
    let mut vals = Vec::with_capacity(args.len());
    for a in args {
        let a = match a {
            spg_sql::ast::Expr::Variadic(inner) => &**inner,
            other => other,
        };
        vals.push(crate::eval::eval_expr(a, row, ctx)?);
    }
    call_as(name, &vals, ctx, true)
}

/// `gathered`: the last argument is a VARIADIC parameter's array already.
fn call_as(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
    gathered: bool,
) -> Result<Option<Value<'static>>, EvalError> {
    if let Some(cat) = ctx.catalog
        && let Some(def) = resolve_overload(cat, name, args, gathered)?
    {
        if crate::procedure::is_procedure(def) {
            let types: Vec<&str> = args
                .iter()
                .map(|v| {
                    v.data_type()
                        .and_then(crate::eval::pg_typeof_name_for_datatype)
                })
                .map(|t| t.unwrap_or("unknown"))
                .collect();
            let shown = spg_sql::namespace::bare_of(name);
            let detail = crate::procedure::called_as_function(shown, &types);
            return Err(EvalError::TypeMismatch { detail });
        }
        if let Some(detail) = ctx.engine.and_then(|e| e.usage_denied(&def.name)) {
            return Err(EvalError::TypeMismatch { detail });
        }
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
        let mut given: Vec<Value<'_>> = args.to_vec();
        let empty = spg_storage::Row::new(Vec::new());
        while let Some(d) = crate::routine_defaults::default_of(def, given.len()) {
            given.push(crate::eval::eval_expr(&d, &empty, ctx)?);
        }
        if !gathered && crate::routine_defaults::variadic(def) {
            let owned = given.into_iter().map(Value::into_owned).collect();
            given = crate::routine_defaults::gather_variadic(def, owned);
        }
        return call_user_function(def, &given, ctx).map(Some);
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

/// The overload a call means: of those taking that many arguments, the one
/// whose declared types the values have, or the only one (its arguments
/// coerce to fit); else the call names no function that exists.
pub(super) fn resolve_overload<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
    args: &[Value<'_>],
    gathered: bool,
) -> Result<Option<&'c spg_storage::FunctionDef>, EvalError> {
    let all = cat.functions_on_path(name);
    if all.is_empty() {
        return Ok(None);
    }
    let by_arity: Vec<&spg_storage::FunctionDef> = all
        .iter()
        .copied()
        .filter(|f| {
            if !gathered {
                return crate::routine_defaults::takes(f, args.len());
            }
            // `VARIADIC arr` passes the array as the last argument
            let inputs = spg_storage::signature::input_args(&f.args_repr);
            crate::routine_defaults::variadic(f)
                && spg_storage::function_arg_types(&inputs).len() == args.len()
        })
        .collect();
    if by_arity.len() == 1 {
        return Ok(Some(by_arity[0]));
    }
    // An exact type match decides between overloads; two that both take
    // the call (one by its defaults) leave it undecided.
    let exact: Vec<&spg_storage::FunctionDef> = by_arity
        .into_iter()
        .filter(|f| {
            let declared =
                spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr));
            declared.iter().zip(args).all(|(d, v)| {
                crate::conversions::type_name_to_data_type(d)
                    .is_some_and(|dt| v.data_type() == Some(dt))
            })
        })
        .collect();
    let sig = || -> Vec<&str> {
        args.iter()
            .map(|v| {
                v.data_type()
                    .and_then(crate::eval::pg_typeof_name_for_datatype)
            })
            .map(|t| t.unwrap_or("unknown"))
            .collect()
    };
    match exact.as_slice() {
        [one] => return Ok(Some(one)),
        [] => {}
        _ => {
            return Err(EvalError::TypeMismatch {
                detail: format!(
                    "function {}({}) is not unique\nHINT:  Could not choose a best candidate \
                     function. You might need to add explicit type casts.",
                    spg_sql::namespace::display_key(name),
                    sig().join(", ")
                ),
            });
        }
    }
    // No overload of that name accepts these arguments — PG's wording.
    Err(EvalError::TypeMismatch {
        detail: format!(
            "function {}({}) does not exist{NO_FUNCTION_HINT}",
            spg_sql::namespace::display_key(name),
            sig().join(", ")
        ),
    })
}

/// The arguments as the parameters declare them. A string is read as the
/// parameter's type, since a literal has none until then; a value of a user
/// type is checked as one: an enum's label, a domain's constraints, each
/// element of an array of either.
pub(super) fn as_declared(
    def: &spg_storage::FunctionDef,
    args: &[Value<'_>],
    cat: Option<&spg_storage::Catalog>,
) -> Result<Vec<Value<'static>>, EvalError> {
    let declared =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&def.args_repr));
    let owned = args.iter().map(|v| v.clone().into_owned());
    if declared.len() != args.len() {
        return Ok(owned.collect());
    }
    owned
        .zip(&declared)
        .map(|(v, d)| as_declared_one(v, d, cat))
        .collect()
}

pub(super) fn as_declared_one(
    v: Value<'static>,
    declared: &str,
    cat: Option<&spg_storage::Catalog>,
) -> Result<Value<'static>, EvalError> {
    let mismatch = |e: crate::EngineError| EvalError::TypeMismatch {
        detail: format!("{e}"),
    };
    if matches!(v, Value::Null) {
        return Ok(v);
    }
    // a row goes to a row type by the cast that checks its columns
    if let (Some(cat), Value::Composite(_)) = (cat, &v)
        && let Some(row) = crate::plpgsql::as_composite(cat, declared, v.clone())
    {
        return row;
    }
    if let Some(cat) = cat
        && let Some((key, array)) = crate::user_type_arrays::resolve_stored_type(cat, declared)
    {
        if array {
            return crate::user_type_arrays::cast(cat, &key, v);
        }
        if let Some(en) = cat.enum_types().get(&key) {
            return crate::eval::user_types::apply_enum_cast(v, en, &key);
        }
        if let Some(dom) = cat.domain_types().get(&key) {
            let v = crate::conversions::coerce_value(v, dom.base_type, "", 0).map_err(mismatch)?;
            let shown = spg_sql::namespace::display_key(&key);
            return crate::eval::apply_domain_constraints(v, dom, &shown, cat);
        }
        return Ok(v);
    }
    match crate::conversions::type_name_to_data_type(declared) {
        Some(ty) if matches!(v, Value::Text(_)) => {
            crate::conversions::coerce_value(v, ty, "", 0).map_err(mismatch)
        }
        _ => Ok(v),
    }
}

/// The parameters as the columns a body reads them through: a parameter of
/// a user type is a column of that type.
pub(super) fn parameter_columns(
    def: &spg_storage::FunctionDef,
    names: &[String],
    values: &[Value<'static>],
    cat: Option<&spg_storage::Catalog>,
) -> Vec<spg_storage::ColumnSchema> {
    let declared =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&def.args_repr));
    names
        .iter()
        .zip(values)
        .enumerate()
        .map(|(i, (n, v))| {
            let ty = v.data_type().unwrap_or(spg_storage::DataType::Text);
            let mut col = spg_storage::ColumnSchema::new(n.clone(), ty, true);
            let user = cat.zip(declared.get(i)).and_then(|(c, d)| {
                crate::user_type_arrays::resolve_stored_type(c, d).map(|(k, a)| (c, k, a))
            });
            if let Some((cat, key, array)) = user {
                if cat.enum_types().contains_key(&key) {
                    col.ty = if array {
                        spg_storage::DataType::TextArray
                    } else {
                        spg_storage::DataType::Text
                    };
                    col.user_enum_type = Some(key);
                } else if cat.domain_types().contains_key(&key) {
                    col.user_domain_type = Some(key);
                } else if array {
                    col.ty = spg_storage::DataType::TextArray;
                    col.user_composite_type = Some(key);
                }
            }
            col
        })
        .collect()
}
