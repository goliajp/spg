//! A call in a column default: a string argument typed as PostgreSQL
//! resolves it, `AT TIME ZONE` and `COALESCE` in their SQL spelling.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, Literal};

use super::{nested, quoted, type_name};

/// The type oids the overloads of `name` with `n` arguments take at
/// position `i`; without an overload of `n` arguments, a shorter one's
/// last argument is the variadic one.
pub(crate) fn overload_types(name: &str, n: usize, i: usize) -> Vec<u32> {
    overload_types_in(name, n, i, false)
}

/// [`overload_types`] over every overload `pg_proc` lists (`listed`), not only those a call
/// resolves among: what a printed constant's type is read off.
fn overload_types_in(name: &str, n: usize, i: usize, listed: bool) -> Vec<u32> {
    let Ok(n) = i32::try_from(n) else {
        return Vec::new();
    };
    let rows = || -> alloc::boxed::Box<dyn Iterator<Item = &'static ProcRow>> {
        if listed {
            alloc::boxed::Box::new(listed_named(name))
        } else {
            alloc::boxed::Box::new(procs_named(name))
        }
    };
    let overloads = |exact: bool| -> Vec<u32> {
        rows()
            .filter(|(.., nargs, _)| {
                if exact {
                    *nargs == n
                } else {
                    (1..n).contains(nargs)
                }
            })
            .filter_map(|(oid, ..)| crate::system_catalog::proc_argtypes::proc_argtypes(*oid))
            .filter_map(|args| args.get(i.min(args.len().saturating_sub(1))).copied())
            .collect()
    };
    let exact = overloads(true);
    if !exact.is_empty() {
        return exact;
    }
    let fewer = overloads(false);
    if fewer.is_empty() && listed {
        return crate::system_catalog::extension_proc_list::parameter_types(name, n as usize, i);
    }
    fewer
}

type ProcRow = (i64, &'static str, &'static str, i32, i64);

fn folded_cmp(a: &str, b: &str) -> core::cmp::Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// The `pg_proc` rows named `name`, ignoring ASCII case, from every list `pg_proc` is built of:
/// what a constant's type is read off, where [`procs_named`] is what a call resolves among.
fn listed_named(name: &str) -> impl Iterator<Item = &'static ProcRow> {
    static BY_NAME: spin::Once<Vec<&'static ProcRow>> = spin::Once::new();
    let rows = BY_NAME.call_once(|| {
        let mut rows: Vec<&'static ProcRow> =
            crate::system_catalog::function_oids::listed_procs().collect();
        rows.sort_by(|a, b| folded_cmp(a.1, b.1));
        rows
    });
    let start = rows.partition_point(|r| folded_cmp(r.1, name).is_lt());
    rows[start..]
        .iter()
        .copied()
        .take_while(move |row| row.1.eq_ignore_ascii_case(name))
}

/// The `pg_proc` rows named `name`, ignoring ASCII case, in table order.
pub(super) fn procs_named(name: &str) -> impl Iterator<Item = &'static ProcRow> {
    static BY_NAME: spin::Once<Vec<usize>> = spin::Once::new();
    let funcs = crate::system_catalog::PG_PROC_FUNCS;
    let at = BY_NAME.call_once(|| {
        let mut at: Vec<usize> = (0..funcs.len()).collect();
        at.sort_by(|a, b| folded_cmp(funcs[*a].1, funcs[*b].1));
        at
    });
    let start = at.partition_point(|r| folded_cmp(funcs[*r].1, name).is_lt());
    at[start..]
        .iter()
        .map(|r| &funcs[*r])
        .take_while(move |row| {
            crate::bump_counter!(crate::cost_counters::PROC_ROWS_READ);
            row.1.eq_ignore_ascii_case(name)
        })
}

/// The type an untyped literal takes as argument `i` of `name` with `n`
/// arguments, as PostgreSQL resolves an unknown one; none for `any` and
/// for a choice PostgreSQL itself refuses as not unique.
pub(crate) fn argument_type(name: &str, n: usize, i: usize) -> Option<&'static str> {
    argument_type_in(name, n, i, false)
}

/// [`argument_type`] as a printed constant is typed, over every overload `pg_proc` lists.
pub(crate) fn printed_argument_type(name: &str, n: usize, i: usize) -> Option<&'static str> {
    argument_type_in(name, n, i, true)
}

fn argument_type_in(name: &str, n: usize, i: usize, listed: bool) -> Option<&'static str> {
    let types = overload_types_in(name, n, i, listed);
    if types.is_empty() || types.contains(&2276) {
        return None;
    }
    // text, then the preferred type of the one category every overload is
    // in: name among strings, float8 among numbers, timestamptz among times
    let all_in = |set: &[u32]| types.iter().all(|t| set.contains(t));
    let pick = if types.contains(&25) {
        25
    } else if let Some(&s) = types.iter().find(|t| matches!(t, 19 | 1042 | 1043)) {
        s
    } else if all_in(&[20, 21, 23, 700, 701, 1700]) && types.contains(&701) {
        701
    } else if all_in(&[1082, 1083, 1114, 1184, 1266]) && types.contains(&1184) {
        1184
    } else if types.iter().all(|&t| t == types[0]) {
        types[0]
    } else {
        return None;
    };
    crate::conversions::regtype_oid_to_name(i64::from(pick))
}

/// A string constant as argument `i` of a call, typed as PostgreSQL types it.
fn argument(name: &str, args: &[Expr], i: usize) -> String {
    match &args[i] {
        Expr::Literal(Literal::String(s)) => match printed_argument_type(name, args.len(), i) {
            // the constant as PostgreSQL prints one of that type
            Some(ty) => crate::conversions::type_name_to_data_type(ty).map_or_else(
                || alloc::format!("{}::{ty}", quoted(s)),
                |dt| super::constant(s, dt),
            ),
            None => quoted(s),
        },
        other => nested(other),
    }
}

/// A constant argument, a negative number among them.
fn constant(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) => true,
        Expr::Unary {
            op: spg_sql::ast::UnOp::Neg,
            expr,
        } => matches!(**expr, Expr::Literal(_)),
        _ => false,
    }
}

pub(super) fn call(e: &Expr, name: &str, args: &[Expr]) -> String {
    let lower = name.to_ascii_lowercase();
    match (lower.as_str(), args) {
        ("nextval" | "currval", [Expr::Literal(Literal::String(seq))]) => {
            alloc::format!("{name}({}::regclass)", quoted(seq))
        }
        // `AT TIME ZONE`, which the parser reads as this call
        ("timezone", [_, at]) => {
            alloc::format!("({} AT TIME ZONE {})", nested(at), argument(name, args, 0))
        }
        ("row", _) => {
            let parts: Vec<String> = args.iter().map(nested).collect();
            alloc::format!("ROW({})", parts.join(", "))
        }
        // a NULL takes the type of the arguments beside it
        ("coalesce", _) => {
            let typed = args.iter().find_map(|a| {
                crate::describe::describe_expr_type(a, &[])
                    .filter(|_| !matches!(a, Expr::Literal(Literal::Null)))
            });
            let parts: Vec<String> = args
                .iter()
                .map(|a| match (a, typed) {
                    (Expr::Literal(Literal::Null), Some(t)) => {
                        alloc::format!("NULL::{}", type_name(t))
                    }
                    _ => nested(a),
                })
                .collect();
            alloc::format!("COALESCE({})", parts.join(", "))
        }
        (_, []) => crate::ddl::pg_parenless_keyword(name)
            .map_or_else(|| alloc::format!("{e}"), String::from),
        // constants converted to the parameter types of the overload they reach, as a CHECK's are
        _ if args.iter().all(constant)
            && let Some(t) =
                crate::catalog_deparse::predicate_text(&alloc::format!("{e}"), &[], None) =>
        {
            t
        }
        _ => {
            let parts: Vec<String> = (0..args.len()).map(|i| argument(name, args, i)).collect();
            // a function named by a keyword is quoted
            let name = match lower.as_str() {
                "position" if matches!(e, Expr::FunctionCall { syntax, .. } if *syntax == CallSyntax::Sql) =>
                {
                    return alloc::format!("POSITION(({}) IN ({}))", parts[1], parts[0]);
                }
                "left" | "right" | "position" => alloc::format!("\"{lower}\""),
                _ => String::from(name),
            };
            alloc::format!("{name}({})", parts.join(", "))
        }
    }
}

/// `args` with each unknown string literal cast to the type PostgreSQL
/// resolves it to for `name`; none when a literal has no such type.
pub(crate) fn typed_unknown_args(name: &str, args: &[Expr]) -> Option<Vec<Expr>> {
    use spg_sql::ast::CastTarget;
    (0..args.len())
        .map(|i| match &args[i] {
            Expr::Literal(Literal::String(_)) => {
                let target =
                    CastTarget::Named(String::from(printed_argument_type(name, args.len(), i)?));
                Some(Expr::Cast {
                    expr: alloc::boxed::Box::new(args[i].clone()),
                    target,
                })
            }
            other => Some(other.clone()),
        })
        .collect()
}

/// As [`typed_unknown_args`], of the overloads whose other arguments take
/// the types `type_of` knows: `overlay(bytea PLACING '\x00' FROM 1)` reads
/// the literal as bytea, as PostgreSQL does. None unless those overloads
/// agree on each literal's type.
pub(crate) fn typed_unknown_args_by(
    name: &str,
    args: &[Expr],
    type_of: impl Fn(&Expr) -> Option<u32>,
) -> Option<Vec<Expr>> {
    let literal = |a: &Expr| matches!(a, Expr::Literal(Literal::String(_)));
    let known: Vec<Option<u32>> = args
        .iter()
        .map(|a| if literal(a) { None } else { type_of(a) })
        .collect();
    let n = i32::try_from(args.len()).ok()?;
    let fits: Vec<&[u32]> = crate::system_catalog::PG_PROC_FUNCS
        .iter()
        .filter(|(_, f, _, nargs, _)| f.eq_ignore_ascii_case(name) && *nargs == n)
        .filter_map(|(oid, ..)| crate::system_catalog::proc_argtypes::proc_argtypes(*oid))
        .filter(|types| {
            known
                .iter()
                .zip(*types)
                .all(|(k, t)| k.is_none_or(|k| k == *t))
        })
        .collect();
    let (first, rest) = fits.split_first()?;
    let typed = |i: usize, a: &Expr| -> Option<Expr> {
        let t = *first.get(i)?;
        if rest.iter().any(|r| r.get(i) != Some(&t)) {
            return None;
        }
        let ty = crate::conversions::regtype_oid_to_name(i64::from(t))?;
        Some(Expr::Cast {
            expr: alloc::boxed::Box::new(a.clone()),
            target: spg_sql::ast::CastTarget::Named(String::from(ty)),
        })
    };
    args.iter()
        .enumerate()
        .map(|(i, a)| {
            if literal(a) {
                typed(i, a)
            } else {
                Some(a.clone())
            }
        })
        .collect()
}
