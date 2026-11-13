//! A built-in call's arguments converted as PostgreSQL 18.6's analysis
//! converts them, before the call runs: `round(r)` over a real reaches
//! `round(double precision)`, `gcd(s, 2)` over a smallint `gcd(integer,
//! integer)`. The built-ins take the types of their own signatures; the
//! conversion is the resolution's, written as a cast.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, Literal};
use spg_storage::{Catalog, ColumnSchema};

use super::{Arg, resolve};

/// Each number among the arguments of the call `name(args)` cast to the
/// parameter type of the built-in overload it reaches, where that is another
/// number type, and an untyped string beside it to its numeric parameter.
pub(crate) fn widen_call(
    name: &str,
    syntax: CallSyntax,
    args: &mut [Expr],
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) {
    // a user function of the name takes part in a resolution this does not make
    if args.is_empty()
        || cat
            .is_some_and(|c| syntax == CallSyntax::Written && !c.functions_on_path(name).is_empty())
    {
        return;
    }
    let Some(kinds) = (args.iter())
        .map(|a| match a {
            Expr::Literal(Literal::String(_) | Literal::Null) => Some(Arg::Unknown),
            _ => crate::describe::describe_expr_type(a, cols)
                .map(|t| Arg::Known(crate::system_catalog::pg_type_oid(t))),
        })
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let Some((params, _)) = resolve(name, &kinds) else {
        return;
    };
    // numbers only: the built-ins read other types by rules of their own
    let number = |t: i64| matches!(t, 20 | 21 | 23 | 700 | 701 | 1700);
    let converts = |k: &Arg, p: i64| matches!(k, Arg::Known(t) if *t != p);
    if !(kinds.iter().zip(params)).any(|(k, p)| converts(k, i64::from(*p))) {
        return;
    }
    for ((a, k), p) in args.iter_mut().zip(kinds).zip(params) {
        let p = i64::from(*p);
        // an untyped string beside a converted number takes its parameter's type
        if !number(p) || !(converts(&k, p) || k == Arg::Unknown) {
            continue;
        }
        let Some(target) =
            crate::conversions::regtype_oid_to_name(p).and_then(crate::bind_params::target_of)
        else {
            continue;
        };
        let inner = core::mem::replace(a, Expr::Literal(Literal::Null));
        *a = Expr::Cast {
            expr: Box::new(inner),
            target,
        };
    }
}
