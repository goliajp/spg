//! A built-in call's arguments as PostgreSQL 18.6's deparse writes them:
//! each converted to the parameter type of the overload the call reaches
//! (`to_char((d)::timestamp with time zone, 'YYYY'::text)`,
//! `round((n)::numeric, 1)`), an untyped string typed as its parameter.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CallSyntax, Expr, Literal};
use spg_storage::DataType;

use super::{Ctx, Parent, literal_type, literals, promote, side};
use crate::default_text::user_call_args::return_unknown;
use crate::default_text::{Arg, polymorphic, resolve, resolve_operator};

pub(super) fn render(name: &str, args: &[Expr], cx: &Ctx<'_>) -> Vec<String> {
    if matches!(name, "coalesce" | "nullif" | "greatest" | "least") {
        // a literal takes the type of the first typed sibling
        let ty = args.iter().find_map(|a| literal_type(a, cx));
        return (args.iter())
            .map(|a| side(a, ty.as_deref(), cx, Parent::Top))
            .collect();
    }
    if let Some(r) = resolved(name, args, cx) {
        return r;
    }
    // a range type's constructor takes its subtype twice, then the bounds as text
    if let Some(sub) = crate::stmt_ranges::constructor_subtype(name).and_then(type_name) {
        let param = |i| if i < 2 { sub.as_str() } else { "text" };
        return (args.iter().enumerate())
            .map(|(i, a)| side(a, Some(param(i)), cx, Parent::Top))
            .collect();
    }
    // a literal typed as the parameter every overload agrees on
    (args.iter().enumerate())
        .map(|(i, a)| {
            // the array a VARIADIC parameter gathers, each element as an argument
            if let Expr::Variadic(inner) = a {
                return alloc::format!("VARIADIC {}", super::render(inner, cx));
            }
            let param = literals::parameter_type(name, args.len(), i, a);
            side(a, param, cx, Parent::Top)
        })
        .collect()
}

fn arg_type(e: &Expr, cx: &Ctx<'_>) -> Option<Arg> {
    Some(match e {
        Expr::Literal(Literal::String(_) | Literal::Null) => Arg::Unknown,
        // an enum's operators and functions are its own, which SPG does not list
        Expr::Column(c)
            if (cx.cols.iter()).any(|k| k.name == c.name && k.user_enum_type.is_some()) =>
        {
            return None;
        }
        _ => Arg::Known(crate::system_catalog::pg_type_oid(
            crate::describe::describe_expr_type(e, cx.cols).or_else(|| catalog_type(e, cx))?,
        )),
    })
}

/// The type of `e` with a user function's call in it typed by the declared
/// return type of the overload it reaches; `None` when `e`'s own type is such
/// a call's and the call reaches none while its overloads return different
/// types, where the first one's could type a literal beside it as the wrong
/// one (`'x'::integer`).
pub(super) fn catalog_type(e: &Expr, cx: &Ctx<'_>) -> Option<DataType> {
    let cat = cx.cat.or(cx.view);
    if cat.is_some_and(|cat| result_unreached(e, cat, cx)) {
        return None;
    }
    crate::describe::describe_expr_in(e, cx.cols, cat).map(|s| s.ty)
}

/// Whether `e`'s result is an unreached user call's: the call itself, or one
/// a `COALESCE`-like call or a `CASE` hands back; a call whose own type is
/// fixed (`length(h(x))`, `h(x)::text`) is not.
fn result_unreached(e: &Expr, cat: &spg_storage::Catalog, cx: &Ctx<'_>) -> bool {
    match e {
        Expr::FunctionCall { name, args, .. }
            if matches!(name.as_str(), "coalesce" | "nullif" | "greatest" | "least") =>
        {
            args.iter().any(|a| result_unreached(a, cat, cx))
        }
        Expr::FunctionCall {
            name,
            args,
            syntax: CallSyntax::Written,
        } => return_unknown(cat, name, args, cx.cols),
        Expr::Case {
            branches,
            else_branch,
            ..
        } => (branches.iter().map(|(_, r)| r))
            .chain(else_branch.as_deref())
            .any(|r| result_unreached(r, cat, cx)),
        _ => false,
    }
}

/// The argument types of a built-in call and the overload they reach.
fn overload(name: &str, args: &[Expr], cx: &Ctx<'_>) -> Option<(Vec<Arg>, &'static [u32], i64)> {
    let kinds = (args.iter())
        .map(|a| arg_type(a, cx))
        .collect::<Option<Vec<_>>>()?;
    let (params, ret) = resolve(name, &kinds)?;
    Some((kinds, params, ret))
}

/// The type a built-in call returns, by the overload it reaches.
pub(super) fn return_type(e: &Expr, cx: &Ctx<'_>) -> Option<i64> {
    let Expr::FunctionCall { name, args, .. } = e else {
        return None;
    };
    overload(name, args, cx).map(|(.., ret)| ret)
}

/// The arguments of a built-in call whose overload resolves.
fn resolved(name: &str, args: &[Expr], cx: &Ctx<'_>) -> Option<Vec<String>> {
    let (kinds, params, _) = overload(name, args, cx)?;
    let rendered = (args.iter().enumerate())
        .map(|(i, a)| written(a, i, &kinds, params, cx, Parent::Top))
        .collect();
    Some(rendered)
}

/// `lhs op rhs` with each side written as the operator it reaches takes it
/// (`j ->> 'k'::text`, `now() - (ts)::timestamp with time zone`), or `None`
/// where no operator answers.
pub(super) fn operator(lhs: &Expr, op: BinOp, rhs: &Expr, cx: &Ctx<'_>) -> Option<String> {
    let (l, r) = (arg_type(lhs, cx)?, arg_type(rhs, cx)?);
    let params = resolve_operator(&alloc::format!("{op}"), l, r)?;
    let kinds = [l, r];
    let at = |right| super::parens::operand_of(op, right);
    Some(alloc::format!(
        "{} {op} {}",
        written(lhs, 0, &kinds, &params, cx, at(false)),
        written(rhs, 1, &kinds, &params, cx, at(true))
    ))
}

/// The type name a parameter is written with: `bpchar` with no length.
fn type_name(oid: i64) -> Option<String> {
    match oid {
        1042 => Some(String::from("bpchar")),
        _ => crate::conversions::regtype_oid_to_name_owned(oid),
    }
}

/// Argument `i` converted to its parameter type; an untyped one at a
/// polymorphic parameter takes the type another argument binds it to.
fn written(e: &Expr, i: usize, kinds: &[Arg], params: &[u32], cx: &Ctx<'_>, at: Parent) -> String {
    let p = i64::from(params[i]);
    let target = if polymorphic(p) {
        (kinds.iter().zip(params))
            .find_map(|(k, q)| match k {
                Arg::Known(t) if *q == params[i] && kinds[i] == Arg::Unknown => Some(*t),
                _ => None,
            })
            .and_then(type_name)
    } else {
        type_name(p)
    };
    match (kinds[i], target) {
        (Arg::Known(t), Some(target)) if t != p => promote::cast_to(e, &target, cx),
        (Arg::Unknown, Some(target)) => side(e, Some(&target), cx, at),
        _ => side(e, None, cx, at),
    }
}
