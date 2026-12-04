//! A call whose name is both a built-in's and a user function's: whether
//! the user function runs first. Candidates taking the call's argument count
//! compete on how well their declared types fit, and between two of the same
//! types the schema earlier on the search path wins, `pg_catalog` counting as
//! first unless the path lists it later. Only exact fits are judged here (a
//! built-in's `VARIADIC "any"` is never one); the rest is the built-in's.

mod clock_names;
pub(crate) mod overlaps;
mod typed_null_fill;

use super::*;
use crate::default_text::user_call_args;
use crate::default_text::user_resolve::Reached;
use spg_storage::FunctionDef;

pub(crate) use clock_names::clock_names_taken;

const UNKNOWN: i64 = 705;
const TEXT: i64 = 25;

/// A call's value: the user function's when it is the one the call
/// resolves to ahead of a built-in of that name, else the dispatch's.
#[inline(never)]
pub(crate) fn eval(
    name: &str,
    syntax: spg_sql::ast::CallSyntax,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if super::info_schema_helpers::reached(ctx.catalog, name, args, ctx.columns).is_some() {
        return super::info_schema_helpers::eval(name, args, row, ctx);
    }
    if let Some(v) = crate::select::one_record_value(name, args, row, ctx)? {
        return Ok(v);
    }
    if let Some(what) = crate::eval::collation_use::needed_by(name) {
        crate::eval::collation_use::check(what, args, ctx)?;
    }
    if user_call_args::older_release_runs_builtin(name) {
        return crate::eval::eval_function_call_arm(name, args, row, ctx);
    }
    if let Some(v) = super::user_typed_call::call(name, syntax, args, row, ctx)? {
        return Ok(v);
    }
    if let Some(v) = typed_null_fill::call(name, args, row, ctx)? {
        return Ok(v);
    }
    if let Some(v) = overlaps::call(name, args, row, ctx)? {
        return Ok(v);
    }
    if let Some(v) = crate::eval::at_time_zone::call(name, syntax, args, row, ctx)? {
        return Ok(v);
    }
    if let Some(v) =
        crate::writing_calls::large_objects::read_in_place(name, syntax, args, row, ctx)?
    {
        return Ok(v);
    }
    match call(name, syntax, args, row, ctx)? {
        Some(v) => Ok(v),
        None => match taken_over(name, args, ctx) {
            Some(TakenOver::Missing) => {
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(crate::eval::eval_expr(a, row, ctx)?);
                }
                let missing = EvalError::TypeMismatch {
                    detail: format!(
                        "function {name}({}) does not exist{NO_FUNCTION_HINT}",
                        arg_type_list(&vals)
                    ),
                };
                Err(crate::eval::name_the_call_pg_s_way(
                    missing, name, args, ctx,
                ))
            }
            Some(TakenOver::Ambiguous(types)) => Err(EvalError::TypeMismatch {
                detail: format!(
                    "function {name}({types}) is not unique\nHINT:  Could not choose a best \
                     candidate function. You might need to add explicit type casts."
                ),
            }),
            None => crate::eval::eval_function_call_arm(name, args, row, ctx).map_err(|e| {
                // PG names the built-in a call in SQL's own syntax reaches too
                if matches!(
                    syntax,
                    spg_sql::ast::CallSyntax::Catalog | spg_sql::ast::CallSyntax::Sql
                ) {
                    crate::catalog_named::named_as_written(e)
                } else {
                    e
                }
            }),
        },
    }
}

enum TakenOver {
    Missing,
    /// the call's types, which the overloads left fit equally
    Ambiguous(String),
}

/// What a call by its old name finds of a built-in a superuser took over
/// (renamed or moved): nothing, or the overloads left fitting it equally;
/// `None` when the call reaches a built-in or a user function as before.
fn taken_over(name: &str, args: &[Expr], ctx: &EvalContext<'_>) -> Option<TakenOver> {
    let cat = ctx.catalog?;
    if !cat.hides_any_builtin(spg_storage::OidClass::Function) {
        return None;
    }
    crate::bump_counter!(crate::cost_counters::BUILTIN_TAKEOVER_SCANS);
    let bare = match name.split_once(spg_sql::namespace::SEP) {
        Some((s, b)) if s.eq_ignore_ascii_case("pg_catalog") => b,
        Some(_) => return None,
        None => name,
    };
    let lower = bare.to_ascii_lowercase();
    let n = args.len();
    let hidden = |oid: i64| {
        cat.builtin_hidden(
            spg_storage::OidClass::Function,
            u32::try_from(oid).unwrap_or(0),
        )
    };
    let overloads: Vec<(i64, &[u32])> = crate::system_catalog::PG_PROC_FUNCS
        .iter()
        .filter(|p| p.1 == lower)
        .filter_map(|p| Some((p.0, crate::system_catalog::builtin_argtypes(p.0)?)))
        .filter(|(_, t)| t.len() == n)
        .collect();
    if !overloads.iter().any(|(o, _)| hidden(*o))
        || cat
            .functions_on_path(name)
            .iter()
            .any(|f| param_oids(f).len() == n)
    {
        return None;
    }
    let types = arg_oids(args, ctx);
    let fits = |declared: &[u32]| {
        types.as_deref().is_none_or(|t| {
            declared
                .iter()
                .zip(t)
                .all(|(d, g)| i64::from(*d) == *g || (*g == UNKNOWN && i64::from(*d) == TEXT))
        })
    };
    if !overloads.iter().any(|(o, t)| hidden(*o) && fits(t)) {
        return None;
    }
    let left = overloads.iter().filter(|(o, _)| !hidden(*o)).count();
    match types {
        Some(t) if left >= 2 && t.contains(&UNKNOWN) => {
            let shown: Vec<&str> = t
                .iter()
                .map(|o| crate::conversions::regtype_oid_to_name(*o).unwrap_or("unknown"))
                .collect();
            Some(TakenOver::Ambiguous(shown.join(", ")))
        }
        _ => Some(TakenOver::Missing),
    }
}

fn call(
    name: &str,
    syntax: spg_sql::ast::CallSyntax,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    if !picks_user(name, syntax, args, ctx) {
        return Ok(None);
    }
    let mut vals = Vec::with_capacity(args.len());
    for a in args {
        vals.push(crate::eval::eval_expr(a, row, ctx)?);
    }
    user_call::call(name, &vals, ctx)
}

/// Whether the call resolves to a user function ahead of the built-in.
pub(crate) fn picks_user(
    name: &str,
    syntax: spg_sql::ast::CallSyntax,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> bool {
    ctx.catalog.is_some_and(|cat| {
        !matches!(
            syntax,
            spg_sql::ast::CallSyntax::Catalog | spg_sql::ast::CallSyntax::Sql
        ) && !spg_sql::namespace::is_qualified(name)
            && cat.path_has_function(name)
            && !user_call_args::older_release_runs_builtin(name)
            && match user_call_args::reach(cat, name, args, ctx.columns) {
                Some((_, reached)) => matches!(reached, Ok(Reached::User(..))),
                None => user_first(cat, name, args, ctx),
            }
    })
}

/// Whether the call resolves to a built-in by its arguments' declared types,
/// though a user function has its name.
pub(super) fn reaches_builtin(
    cat: &spg_storage::Catalog,
    name: &str,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> bool {
    matches!(
        user_call_args::reach(cat, name, args, ctx.columns),
        Some((_, Ok(Reached::Builtin)))
    )
}

fn user_first(
    cat: &spg_storage::Catalog,
    name: &str,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> bool {
    let lower = name.to_ascii_lowercase();
    let builtins: Vec<&[u32]> = crate::system_catalog::PG_PROC_FUNCS
        .iter()
        .filter(|p| p.1 == lower)
        .filter(|p| {
            !cat.builtin_hidden(
                spg_storage::OidClass::Function,
                u32::try_from(p.0).unwrap_or(0),
            )
        })
        .filter_map(|p| crate::system_catalog::builtin_argtypes(p.0))
        .collect();
    if builtins.is_empty() {
        return false;
    }
    let n = args.len();
    let users: Vec<(&FunctionDef, Vec<Option<i64>>)> = cat
        .functions_on_path(name)
        .into_iter()
        .map(|f| (f, param_oids(f)))
        .filter(|(_, p)| p.len() == n)
        .collect();
    if users.is_empty() {
        return false;
    }
    let reachable = |oid: i64| {
        !cat.builtin_hidden(
            spg_storage::OidClass::Function,
            u32::try_from(oid).unwrap_or(0),
        )
    };
    if !crate::default_text::builtin_procs::takes(&lower, n, reachable) {
        return true;
    }
    let Some(types) = arg_oids(args, ctx) else {
        return false;
    };
    let fits =
        |declared: i64, given: i64| declared == given || (given == UNKNOWN && declared == TEXT);
    let Some((f, _)) = users.iter().find(|(_, p)| {
        p.iter()
            .zip(&types)
            .all(|(p, t)| p.is_some_and(|p| fits(p, *t)))
    }) else {
        return false;
    };
    let builtin_fits = builtins
        .iter()
        .any(|b| b.len() == n && b.iter().zip(&types).all(|(b, t)| fits(i64::from(*b), *t)));
    !builtin_fits || before_catalog(spg_sql::namespace::schema_of(&f.name), ctx)
}

/// A user function's parameter types as type OIDs; none for a non-built-in type.
fn param_oids(f: &FunctionDef) -> Vec<Option<i64>> {
    spg_storage::signature::identity_types(&f.args_repr)
        .iter()
        .map(|t| {
            crate::conversions::type_name_to_data_type(t).map(crate::system_catalog::pg_type_oid)
        })
        .collect()
}

/// The call's argument types as type OIDs, `unknown` for a bare string
/// literal; none when one cannot be told without evaluating it.
fn arg_oids(args: &[Expr], ctx: &EvalContext<'_>) -> Option<Vec<i64>> {
    args.iter()
        .map(|a| {
            if crate::eval::is_unknown_string_literal(a) {
                Some(UNKNOWN)
            } else {
                crate::describe::describe_expr(a, ctx.columns)
                    .map(|s| crate::system_catalog::pg_type_oid(s.ty))
            }
        })
        .collect()
}

/// Whether `schema` comes before the search path's `pg_catalog` (first when unlisted).
fn before_catalog(schema: &str, ctx: &EvalContext<'_>) -> bool {
    let raw = ctx.engine.and_then(|e| e.session_param("search_path"));
    ahead_of_catalog(raw)
        .iter()
        .any(|s| s.eq_ignore_ascii_case(schema))
}

/// The schemas a search path lists before an explicit `pg_catalog`.
pub(crate) fn ahead_of_catalog(raw: Option<&str>) -> Vec<String> {
    let mut entries = crate::acl::schema_gate::path::entries(raw.unwrap_or_default());
    match entries
        .iter()
        .position(|e| e.eq_ignore_ascii_case("pg_catalog"))
    {
        Some(c) => {
            entries.truncate(c);
            entries
        }
        None => Vec::new(),
    }
}
