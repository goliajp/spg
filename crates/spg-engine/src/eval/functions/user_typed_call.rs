//! A call between user overloads that differ only in a user type.
//!
//! An enum's or a domain's value carries no type, so the values alone
//! cannot tell `h(s1.mood)` from `h(mood)`. PostgreSQL 18.6 resolves the
//! call by the types its arguments are declared as: a cast's target, a
//! column's type. This does the same before the values are compared.

use super::*;
use spg_storage::{Catalog, FunctionDef};

/// A user type's key and whether it is the type's array.
fn type_key(cat: &Catalog, word: &str) -> Option<(String, bool)> {
    crate::user_type_arrays::resolve_stored_type(cat, word)
}

/// The one overload of `name` whose parameters are declared as the user
/// types the arguments are; `None` when no argument has a user type, or
/// the declared types leave more than one, or none.
fn declared_overload<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<&'c FunctionDef> {
    let bare = spg_sql::namespace::bare_of(name);
    if args.is_empty() || !(cat.path_has_function(bare) || spg_sql::namespace::is_qualified(name)) {
        return None;
    }
    let declared: Vec<Option<(String, bool)>> = args
        .iter()
        .map(|a| crate::user_operators::declared_user_type(a, ctx).and_then(|t| type_key(cat, t)))
        .collect();
    if declared.iter().all(Option::is_none) {
        return None;
    }
    let candidates: Vec<&FunctionDef> = cat
        .functions_on_path(name)
        .into_iter()
        .filter(|f| crate::routine_defaults::takes(f, args.len()))
        .collect();
    if candidates.len() < 2 {
        return None;
    }
    let fits = |f: &&FunctionDef| {
        let params =
            spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr));
        declared.iter().zip(&params).all(|(d, p)| {
            d.as_ref()
                .is_none_or(|d| type_key(cat, p).as_ref() == Some(d))
        })
    };
    match candidates
        .into_iter()
        .filter(fits)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [one] => Some(one),
        _ => None,
    }
}

/// The one overload of `name` whose parameters are exactly the built-in
/// types the arguments are declared as, where the values cannot tell
/// them apart: `fy(v)` over a varchar column, `fy('x'::varchar)` with both
/// `fy(text)` and `fy(varchar)` declared. `None` when an argument's type is
/// not known (an untyped literal), or no single overload matches.
fn builtin_declared_overload<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<&'c FunctionDef> {
    use spg_storage::DataType as D;
    let bare = spg_sql::namespace::bare_of(name);
    // a built-in's name is settled against pg_catalog elsewhere, and an
    // overload taking the call by its defaults leaves it undecided there
    if args.is_empty()
        || crate::system_catalog::has_builtin_named(bare)
        || (crate::eval::arity::KNOWN_FUNCTION_NAMES)
            .binary_search(&bare.to_ascii_lowercase().as_str())
            .is_ok()
        || crate::writing_calls::large_objects::returns(bare, args.len()).is_some()
        || spg_sql::namespace::schema_of(name).eq_ignore_ascii_case("pg_catalog")
        || !(cat.path_has_function(bare) || spg_sql::namespace::is_qualified(name))
        || (cat.functions_on_path(name).into_iter())
            .filter(|f| crate::routine_defaults::takes(f, args.len()))
            .any(|f| {
                spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr))
                    .len()
                    != args.len()
            })
    {
        return None;
    }
    // a length or precision does not tell overloads apart
    let plain = |t: D| match t {
        D::Varchar(_) => D::Varchar(0),
        D::Char(_) => D::Char(0),
        D::Numeric { .. } => D::Numeric {
            precision: 0,
            scale: 0,
        },
        other => other,
    };
    let declared: Vec<D> = args
        .iter()
        .map(|a| crate::describe::describe_expr_type(a, ctx.columns).map(plain))
        .collect::<Option<_>>()?;
    let matching = |declared: &[D]| -> Vec<&'c FunctionDef> {
        (cat.functions_on_path(name).into_iter())
            .filter(|f| crate::routine_defaults::takes(f, args.len()))
            .filter(|f| {
                let params = spg_storage::function_arg_types_written(
                    &spg_storage::signature::input_args(&f.args_repr),
                );
                params.len() == declared.len()
                    && params.iter().zip(declared).all(|(p, d)| {
                        crate::conversions::type_name_to_data_type(p).map(plain) == Some(*d)
                    })
            })
            .collect()
    };
    // with no exact match, a `char` or `name` argument goes to text, the
    // preferred type of its category (as PostgreSQL resolves `fy(c)`)
    let preferred: Vec<D> = (declared.iter())
        .map(|d| match d {
            D::Char(_) | D::Name => D::Text,
            other => *other,
        })
        .collect();
    match matching(&declared).as_slice() {
        [one] => Some(one),
        [] => match matching(&preferred).as_slice() {
            [one] => Some(one),
            _ => None,
        },
        _ => None,
    }
}

/// The value of a call the declared argument types settle, or `None` to
/// leave the call to the usual dispatch.
pub(super) fn call(
    name: &str,
    syntax: spg_sql::ast::CallSyntax,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    // a call in SQL's own syntax is the catalog's, whatever the path holds
    let resolved = match ctx.catalog {
        Some(cat) if syntax == spg_sql::ast::CallSyntax::Written => {
            crate::default_text::user_call_args::picked(cat, name, args, ctx.columns)?
        }
        _ => None,
    };
    let Some(def) = resolved.or_else(|| {
        let cat = ctx.catalog?;
        declared_overload(cat, name, args, ctx)
            .or_else(|| builtin_declared_overload(cat, name, args, ctx))
    }) else {
        return Ok(None);
    };
    let mut vals = Vec::with_capacity(args.len());
    let gathered = matches!(args.last(), Some(Expr::Variadic(_)));
    for a in args {
        let a = match a {
            Expr::Variadic(inner) => &**inner,
            other => other,
        };
        vals.push(crate::eval::eval_expr(a, row, ctx)?);
    }
    let constant = args
        .iter()
        .all(crate::eval::functions::sql_frame::is_constant_arg);
    let result = super::sql_frame::with_constant_args(constant, || {
        user_call::call_def(def, name, &vals, ctx, gathered)
    })
    .map(Some);
    // a procedure's refusal names an untyped literal as PG does
    if crate::procedure::is_procedure(def) {
        return result.map_err(|e| crate::eval::name_the_call_pg_s_way(e, name, args, ctx));
    }
    result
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

/// Whether an integer is handed to a parameter of a wider number, whose type
/// the body's own calls resolve by.
fn widens(v: &Value<'_>, ty: spg_storage::DataType) -> bool {
    use crate::describe::numeric_rank;
    matches!(v, Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_))
        && (v.data_type().and_then(numeric_rank)).is_some_and(|r| numeric_rank(ty) > Some(r))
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
        Some(ty) if matches!(v, Value::Text(_)) || widens(&v, ty) => {
            crate::conversions::coerce_value(v, ty, "", 0).map_err(mismatch)
        }
        _ => Ok(v),
    }
}
