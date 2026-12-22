//! A call of a built-in whose arguments' types are all certain without a
//! column (a literal, a cast, the clock), refused where no overload takes
//! them, before any row is read, as PostgreSQL 18.6 refuses it. Only the
//! types are looked at: a call of constants can wait or allocate, so
//! it is never run here. Only the names in `judged` are answered for.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, CastTarget, Expr, Literal, SelectStatement};
use spg_storage::Catalog;

use crate::EngineError;
use crate::conversions::{regtype_name_to_oid, regtype_oid_to_name, type_name_to_data_type};
use crate::eval::{EvalError, NO_FUNCTION_HINT};
use crate::system_catalog::{pg_type_oid, proc_argtypes::proc_argtypes};

mod judged;

/// An untyped string or NULL, which any parameter takes.
const UNKNOWN: i64 = 0;

/// The types an argument is judged by; one of any other type leaves the
/// call alone.
const CERTAIN: [i64; 20] = [
    16, 17, 20, 21, 23, 25, 114, 700, 701, 1042, 1043, 1082, 1083, 1114, 1184, 1186, 1266, 1700,
    2950, 3802,
];

/// PostgreSQL's refusal of `e`, a call as written, or `None`.
pub(crate) fn refusal(e: &Expr, cat: &Catalog) -> Option<EvalError> {
    let Expr::FunctionCall { name, .. } = e else {
        return None;
    };
    // an outer row's value stands as a literal here, not of its column's type
    if crate::replay_mode::legacy_diagnostics() || crate::unread::outer_checked::active() {
        return None;
    }
    let refused = stated(e)?;
    (cat.functions_on_path(name).is_empty() && cat.aggregates_on_path(name).is_empty())
        .then_some(refused)
}

/// The refusal of a built-in call as a client wrote it, from its name and
/// its arguments' types alone, or `None` where it is not refused so.
#[must_use]
pub fn written_call_refusal(e: &Expr) -> Option<EvalError> {
    stated(e)
}

/// The refusal of `e` from its name and its arguments' types alone, with
/// no catalog: what a call written this way is refused with where no user
/// function or aggregate has its name.
pub(crate) fn stated(e: &Expr) -> Option<EvalError> {
    let Expr::FunctionCall { name, args, syntax } = e else {
        return None;
    };
    if !syntax.is_written() || spg_sql::namespace::is_qualified(name) {
        return None;
    }
    let given = args
        .iter()
        .map(certain_type)
        .collect::<Option<Vec<i64>>>()?;
    if given.iter().all(|t| *t == UNKNOWN)
        || overloads(name, given.len()).is_none_or(|oids| takes(oids, &given))
    {
        return None;
    }
    Some(EvalError::TypeMismatch {
        detail: alloc::format!(
            "function {} does not exist{NO_FUNCTION_HINT}",
            worded_types(name, &given)
        ),
    })
}

/// `name(types)` as a refusal words a call whose argument types are `given`.
fn worded_types(name: &str, given: &[i64]) -> String {
    let types: Vec<&str> = given
        .iter()
        .map(|t| regtype_oid_to_name(*t).unwrap_or("unknown"))
        .collect();
    alloc::format!("{name}({})", types.join(", "))
}

/// The same for a call of `name` with `args`, where every argument's type
/// is certain.
pub(crate) fn worded(name: &str, args: &[Expr]) -> Option<String> {
    let given = args.iter().map(certain_type).collect::<Option<Vec<_>>>()?;
    Some(worded_types(name, &given))
}

/// Every call in `e`, text the catalog stores, that a client's statement
/// would be refused for: marked as the built-in it reached when `e` was
/// stored, whatever statement `e` becomes a part of.
pub(crate) fn keep_stored(e: &mut Expr, cat: &Catalog) {
    keep(e, None, cat);
}

/// The same for the calls of `name` alone: a string body's calls of the
/// function being made, which PostgreSQL finds in the catalog by then.
pub(crate) fn keep_calls_of(e: &mut Expr, name: &str, cat: &Catalog) {
    keep(e, Some(name), cat);
}

fn keep(e: &mut Expr, only: Option<&str>, cat: &Catalog) {
    let _ = e.for_each_node_mut::<EngineError>(
        &mut |n| {
            if refusal(n, cat).is_some()
                && let Expr::FunctionCall { name, syntax, .. } = n
                && only.is_none_or(|o| o == name)
            {
                *syntax = CallSyntax::Catalog;
            }
            Ok(())
        },
        &mut |sub| keep_query(sub, only, cat),
    );
}

pub(crate) fn keep_stored_query(s: &mut SelectStatement, cat: &Catalog) -> Result<(), EngineError> {
    keep_query(s, None, cat)
}

fn keep_query(
    s: &mut SelectStatement,
    only: Option<&str>,
    cat: &Catalog,
) -> Result<(), EngineError> {
    crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        keep(e, only, cat);
        Ok(())
    })
}

/// The oids of the built-in `name`'s overloads of `count` arguments, when
/// it is one of the judged.
fn overloads(name: &str, count: usize) -> Option<&'static [i64]> {
    judged::JUDGED
        .binary_search_by(|(n, k, _)| (*n, usize::from(*k)).cmp(&(name, count)))
        .ok()
        .map(|i| judged::JUDGED[i].2)
}

/// Whether one of `oids` takes arguments of types `given`.
fn takes(oids: &[i64], given: &[i64]) -> bool {
    oids.iter()
        .filter_map(|oid| proc_argtypes(*oid))
        .any(|params| {
            params
                .iter()
                .zip(given)
                .all(|(p, g)| fits(i64::from(*p), *g))
        })
}

fn fits(param: i64, given: i64) -> bool {
    given == UNKNOWN || param == given || crate::casts::implicit(given, param)
}

/// The type of an argument that is the same whatever the statement reads.
fn certain_type(e: &Expr) -> Option<i64> {
    let oid = match e {
        Expr::Literal(Literal::String(_) | Literal::Null) => return Some(UNKNOWN),
        Expr::Literal(Literal::Integer(n)) if i32::try_from(*n).is_err() => return None,
        Expr::Literal(
            Literal::Integer(_)
            | Literal::Bool(_)
            | Literal::Date { .. }
            | Literal::Timestamp { .. }
            | Literal::TimestampTz { .. },
        ) => pg_type_oid(crate::describe::describe_expr_type(e, &[])?),
        Expr::Literal(Literal::Interval { .. }) => 1186,
        Expr::Cast { target, .. } => cast_type(target)?,
        Expr::FunctionCall { .. } if crate::clock::folds_clock_call(e, false) => {
            pg_type_oid(crate::describe::describe_expr_type(e, &[])?)
        }
        _ => return None,
    };
    CERTAIN.contains(&oid).then_some(oid)
}

fn cast_type(target: &CastTarget) -> Option<i64> {
    match target {
        CastTarget::Float => Some(701),
        CastTarget::Named(name) => regtype_name_to_oid(name).or_else(|| {
            // `numeric(4,1)`, `time(3)`
            let ty = name.contains('(').then(|| type_name_to_data_type(name))?;
            ty.map(pg_type_oid)
        }),
        other => regtype_name_to_oid(&alloc::string::ToString::to_string(other)),
    }
}

#[cfg(test)]
mod tests;
