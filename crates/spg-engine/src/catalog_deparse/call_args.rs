//! A built-in call's arguments as PostgreSQL 18.6's deparse writes them:
//! each converted to the parameter type of the overload the call reaches
//! (`to_char((d)::timestamp with time zone, 'YYYY'::text)`,
//! `round((n)::numeric, 1)`), an untyped string typed as its parameter.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};

use super::{Ctx, Parent, literal_type, literals, promote, side};
use crate::default_text::{Arg, polymorphic, resolve};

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
    // a literal typed as the parameter every overload agrees on
    (args.iter().enumerate())
        .map(|(i, a)| {
            let param = literals::parameter_type(name, args.len(), i, a);
            side(a, param, cx, Parent::Top)
        })
        .collect()
}

fn arg_type(e: &Expr, cx: &Ctx<'_>) -> Option<Arg> {
    Some(match e {
        Expr::Literal(Literal::String(_) | Literal::Null) => Arg::Unknown,
        _ => Arg::Known(crate::system_catalog::pg_type_oid(
            crate::describe::describe_expr_type(e, cx.cols)?,
        )),
    })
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
    let rendered = (args.iter().zip(kinds).zip(params))
        .map(|((a, k), p)| {
            let p = i64::from(*p);
            let Some(target) = (!polymorphic(p))
                .then(|| crate::conversions::regtype_oid_to_name_owned(p))
                .flatten()
            else {
                return side(a, None, cx, Parent::Top);
            };
            match k {
                Arg::Known(t) if t != p => promote::cast_to(a, &target, cx),
                _ => side(a, Some(&target), cx, Parent::Top),
            }
        })
        .collect();
    Some(rendered)
}
