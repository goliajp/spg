//! A call of a user function, resolved from the declared types of its
//! arguments as PostgreSQL 18.6 resolves it when it analyses the
//! statement: refused before any row is read when no overload or more than
//! one fits, run as the overload it reaches, and stored in a view with each
//! argument converted to its parameter type (`one((v)::text)`), which is
//! how PostgreSQL writes the conversion back.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType, OidClass};

use crate::default_text::user_resolve::{Reached, reach_call, refusal};
use crate::default_text::{Arg, Unresolved};
use crate::describe::call_args::{CallArgs, Typed};

mod shadowed;
pub(crate) use shadowed::{bind_shadowing, bind_shadowing_call, write_call, write_calls};

/// The declared type of a call's argument: an untyped string or NULL has
/// none yet, a column or a cast of a user type has that type's. `None`
/// where it cannot be told without a value, or is a placeholder's.
pub(crate) fn arg_kind(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Option<Arg> {
    kind_of(e, cols, cat, &|| {
        let typed = Typed::of(e, cols, Some(cat));
        // not the first overload's result: the call's type cannot be told
        typed.ty().filter(|_| !typed.overload_open(e, cat))
    })
}

/// [`arg_kind`], `typed` the type `e` is described with, asked for only
/// where it decides.
fn kind_of(
    e: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
    typed: &dyn Fn() -> Option<DataType>,
) -> Option<Arg> {
    let known = || {
        let mut placeholder = false;
        crate::describe::walk_expr(e, &mut |n| placeholder |= matches!(n, Expr::Placeholder(_)));
        if placeholder {
            return None;
        }
        typed().map(|ty| Arg::Known(crate::system_catalog::pg_type_oid(ty)))
    };
    let user = |key: &str| {
        crate::user_type_arrays::type_identity(cat, key, false).map(|(oid, _)| Arg::Known(oid))
    };
    match e {
        Expr::Literal(Literal::String(_) | Literal::Null) => Some(Arg::Unknown),
        Expr::Variadic(inner) => arg_kind(inner, cols, cat),
        Expr::Placeholder(_) => None,
        Expr::Column(c) => {
            let col = crate::describe::columns::column(cols, c);
            match col.and_then(|k| k.user_enum_type.as_ref().or(k.user_domain_type.as_ref())) {
                Some(key) => user(key),
                // a row type's column is stored as jsonb, which is not its type;
                // an array of one keeps the built-in array type anyarray reaches
                None => match (col.filter(|k| k.user_composite_type.is_some()))
                    .and_then(|k| crate::user_type_arrays::column_user_type(cat, k))
                {
                    Some((key, false)) => user(key),
                    _ => known(),
                },
            }
        }
        Expr::Cast {
            target: CastTarget::Named(t),
            ..
        } if crate::conversions::regtype_name_to_oid(t).is_none() => {
            match crate::user_type_arrays::resolve_stored_type(cat, t) {
                Some((key, false)) => user(&key),
                Some((key, true)) => crate::user_type_arrays::type_identity(cat, &key, true)
                    .map(|(oid, _)| Arg::Known(oid)),
                None => known(),
            }
        }
        _ => known(),
    }
}

/// The argument types of a call and what they reach; `None` when no user
/// function has the name, or an argument's type cannot be told.
pub(crate) fn reach<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<(Vec<Arg>, Result<Reached<'c>, Unresolved>)> {
    reach_typed(cat, name, &CallArgs::new(args, cols, Some(cat)))
}

/// [`reach`] over arguments a call has typed.
pub(crate) fn reach_typed<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &CallArgs<'_>,
) -> Option<(Vec<Arg>, Result<Reached<'c>, Unresolved>)> {
    // no user function is kept in information_schema, and `public`'s is another
    if crate::eval::functions::info_schema_helpers::qualified(name).is_some() {
        return None;
    }
    let bare = spg_sql::namespace::bare_of(name);
    if !(cat.path_has_function(bare) || spg_sql::namespace::is_qualified(name))
        || older_release_runs_builtin(name)
    {
        return None;
    }
    let kinds = (args.exprs.iter().enumerate())
        .map(|(i, e)| {
            kind_of(e, args.cols, cat, &|| {
                let typed = args.typed(i)?;
                typed.ty().filter(|_| !typed.overload_open(e, cat))
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let gathered = matches!(args.exprs.last(), Some(Expr::Variadic(_)));
    let reached = reach_call(cat, name, &kinds, gathered)?;
    Some((kinds, reached))
}

/// A release before 9.2.0 ran an unqualified call of a built-in's name
/// through the built-in dispatch, whatever user function shared it and past
/// the handling added since: what it logged replays to what it committed
/// (`num_nulls(1, 'abc')` 0, an OVERLAPS with an interval end false).
pub(crate) fn older_release_runs_builtin(name: &str) -> bool {
    crate::replay_mode::older_release()
        && !spg_sql::namespace::is_qualified(name)
        && !users_only(name)
}

/// Whether a name no built-in has: only then is a call that reaches no
/// function refused here, as SPG's built-ins are not all listed.
fn users_only(name: &str) -> bool {
    let bare = spg_sql::namespace::bare_of(name);
    !crate::system_catalog::has_builtin_named(bare)
        && (crate::eval::arity::KNOWN_FUNCTION_NAMES)
            .binary_search(&bare.to_ascii_lowercase().as_str())
            .is_err()
}

/// The user function a call reaches by its arguments' declared types, or
/// PostgreSQL's refusal where none or several fit; `None` to leave the call
/// to the dispatch, a built-in's or one whose types are not all known.
pub(crate) fn picked<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Result<Option<&'c spg_storage::FunctionDef>, crate::eval::EvalError> {
    match reach(cat, name, args, cols) {
        Some((_, Ok(Reached::User(def, _)))) => Ok(Some(def)),
        // a call several functions fit equally, a built-in among them, was
        // run as the built-in before it was refused: a log replays it so
        Some((kinds, Err(why)))
            if users_only(name)
                || (why == Unresolved::Ambiguous && !crate::replay_mode::active()) =>
        {
            Err(refusal(cat, name, &kinds, why))
        }
        _ => Ok(None),
    }
}

/// The refusal of a call of `name` that reaches no user function or more
/// than one, made from the declared types before any row is read.
pub(crate) fn refused(
    cat: &Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<crate::eval::EvalError> {
    picked(cat, name, args, cols).err()
}

/// The parameter types a call reaching a user function converts its
/// arguments to.
pub(crate) fn reached_params(
    cat: &Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<Vec<i64>> {
    match reach(cat, name, args, cols)? {
        (_, Ok(Reached::User(_, params))) => Some(params),
        _ => None,
    }
}

/// The type a call of a user function returns: the one of the overload it
/// reaches, else the one every overload of the name declares.
pub(crate) fn returns<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<&'c str> {
    match reach(cat, name, args, cols) {
        Some((_, Ok(Reached::User(def, _)))) => return Some(def.returns.trim()),
        // a built-in answers, and its type is its own
        Some((_, Ok(Reached::Builtin | Reached::Helper))) => return None,
        _ => {}
    }
    declared_by_all(&cat.functions_on_path(name))
}

/// The return type every one of `defs` declares.
fn declared_by_all<'c>(defs: &[&'c spg_storage::FunctionDef]) -> Option<&'c str> {
    let declared = defs.first()?.returns.trim();
    defs.iter()
        .all(|d| d.returns.trim() == declared)
        .then_some(declared)
}

/// Whether the user functions a call of `name` finds disagree on what they return.
pub(crate) fn returns_differ(cat: &Catalog, name: &str) -> bool {
    let defs = cat.functions_on_path(name);
    !defs.is_empty() && declared_by_all(&defs).is_none()
}

/// Whether a call of a user function's name reaches no overload by its
/// arguments' declared types while the overloads disagree on what they
/// return, so the call's type cannot be told.
pub(crate) fn return_unknown(
    cat: &Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> bool {
    returns_differ(cat, name) && !matches!(reach(cat, name, args, cols), Some((_, Ok(_))))
}

/// The user function a call reaches by the declared types of its arguments
/// alone, with no columns in scope.
pub(crate) fn reached_def<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
) -> Option<&'c spg_storage::FunctionDef> {
    reached_over(cat, name, args, &[])
}

/// [`reached_def`], with `cols` in scope.
pub(crate) fn reached_over<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<&'c spg_storage::FunctionDef> {
    match reach(cat, name, args, cols)? {
        (_, Ok(Reached::User(def, _))) => Some(def),
        _ => None,
    }
}

/// The type a parameter of type `oid` is cast to.
fn cast_target(cat: &Catalog, oid: i64) -> Option<CastTarget> {
    // by PostgreSQL's own name, which a stored default's text keeps
    if oid == 1042 {
        return Some(CastTarget::Named(String::from("bpchar")));
    }
    if let Some(name) = crate::conversions::regtype_oid_to_name(oid) {
        return Some(CastTarget::Named(String::from(name)));
    }
    let key = cat.object_for_oid(OidClass::Type, u32::try_from(oid).ok()?)?;
    Some(CastTarget::Named(spg_sql::namespace::written_key(key)))
}

/// Whether `oid` is a domain's.
fn is_domain(cat: &Catalog, oid: i64) -> bool {
    let key = u32::try_from(oid)
        .ok()
        .and_then(|o| cat.object_for_oid(OidClass::Type, o));
    key.is_some_and(|k| cat.domain_types().get(k).is_some())
}

/// A call reaching a user function, bound to it with `bind`, and each argument
/// cast to its parameter type where it is not of that type already, a
/// domain column kept as the domain it is (bare, where it would read as its
/// base type), and the arguments a VARIADIC parameter gathers written as
/// the array they make.
fn convert_args(
    name: &mut String,
    args: &mut Vec<Expr>,
    cols: &[ColumnSchema],
    cat: &Catalog,
    bind: bool,
) {
    if super::variadic_args::convert(name, args, cols, cat) {
        return;
    }
    let Some((kinds, Ok(Reached::User(def, params)))) = reach(cat, name, args, cols) else {
        return;
    };
    if bind && !spg_sql::namespace::is_qualified(name) {
        *name = def.written_name();
    }
    for ((a, k), p) in args.iter_mut().zip(kinds).zip(params) {
        if k == Arg::Known(p) && !(matches!(a, Expr::Column(_)) && is_domain(cat, p)) {
            continue;
        }
        // a polymorphic parameter takes the argument as its own type: no
        // value is of type anyarray, so a cast to it could never run
        if super::polymorphic(p) {
            continue;
        }
        let Some(target) = cast_target(cat, p) else {
            continue;
        };
        let inner = core::mem::replace(a, Expr::Literal(Literal::Null));
        *a = Expr::Cast {
            expr: Box::new(inner),
            target,
        };
    }
    if crate::routine_defaults::variadic(def) {
        let fixed = spg_storage::signature::identity_types(&def.args_repr).len() - 1;
        let gathered = args.split_off(fixed.min(args.len()));
        args.push(Expr::Variadic(Box::new(Expr::Array(gathered))));
    }
}

/// Each call of a user function in an expression a table stores (a CHECK,
/// a default, an index key) converted the same way, over `cols`; one by a
/// name a built-in has too is bound to the user function, which a later
/// search path would otherwise pass over for the built-in.
pub(crate) fn convert_expr(e: &mut Expr, cols: &[ColumnSchema], cat: &Catalog) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, syntax } = n
                && syntax.is_written()
            {
                let shadows = super::builtin_procs::is_name(name);
                convert_args(name, args, cols, cat, shadows);
            }
            Ok(())
        },
        &mut |sub| {
            convert_select(sub, cols, cat);
            Ok(())
        },
    );
}

/// An index's keys and predicate over its table's columns: refused where
/// a call reaches no user function or several, as PostgreSQL refuses it,
/// else each call converted.
pub(crate) fn convert_index(
    stmt: &mut spg_sql::ast::CreateIndexStatement,
    cat: &Catalog,
) -> Result<(), crate::EngineError> {
    let Some(t) = cat.get_written(&stmt.table, stmt.table_qualified) else {
        return Ok(());
    };
    let cols = &t.schema().columns;
    let parts = (stmt.expression.iter_mut()).chain(stmt.extra_expressions.iter_mut().flatten());
    for e in parts.chain(stmt.partial_predicate.iter_mut()) {
        let mut err = None;
        crate::describe::walk_expr(e, &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n
                && err.is_none()
            {
                err = refused(cat, name, args, cols);
            }
        });
        if let Some(err) = err {
            return Err(crate::EngineError::Eval(err));
        }
        convert_expr(e, cols, cat);
    }
    Ok(())
}

/// Each call of a user function in a view body being stored, its
/// arguments converted, every level with the columns of its own FROM and
/// those it is nested in.
pub(crate) fn convert_select(s: &mut SelectStatement, outer: &[ColumnSchema], cat: &Catalog) {
    each_call(s, outer, cat, &mut |name, args, cols| {
        convert_args(name, args, cols, cat, true);
    });
}

type OnCall<'f> = dyn FnMut(&mut String, &mut Vec<Expr>, &[ColumnSchema]) + 'f;

fn each_call(s: &mut SelectStatement, outer: &[ColumnSchema], cat: &Catalog, f: &mut OnCall<'_>) {
    let ctes: Vec<&spg_sql::ast::Cte> = s.ctes.iter().collect();
    let mut cols: Vec<ColumnSchema> = (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .filter_map(|t| {
            let typing = crate::describe_sample::Typing::Static;
            crate::describe::relation_columns(t, cat, typing, &ctes, 0)
        })
        .flatten()
        .collect();
    cols.extend(outer.iter().cloned());
    let f = core::cell::RefCell::new(f);
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
            &mut |n| {
                if let Expr::FunctionCall { name, args, syntax } = n
                    && syntax.is_written()
                {
                    (*f.borrow_mut())(name, args, &cols);
                }
                Ok(())
            },
            &mut |sub| {
                each_call(sub, &cols, cat, &mut **f.borrow_mut());
                Ok(())
            },
        );
        Ok(())
    });
}
