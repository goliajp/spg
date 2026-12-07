//! Calls whose answer depends on the session's time zone once an argument
//! is a timestamptz: an unknown literal beside one is a timestamptz too
//! where an overload takes one, `date_part` reads the session's calendar as
//! EXTRACT does, and `age` counts between the session's wall clocks.

use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, CastTarget, Expr, Literal};
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError, eval_expr};

#[inline(never)]
pub(super) fn dispatch(
    name: &str,
    syntax: CallSyntax,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if syntax == CallSyntax::Sql
        && ctx.mysql_dialect
        && name == super::mysql_temporal_cmp::INVALID_DATE_ROW_BIND
    {
        return super::mysql_temporal_cmp::invalid_date_row_bind(args, row, ctx);
    }
    if super::regex_operator::keeps_padding(name, syntax, ctx) {
        return super::regex_operator::call(name, args, row, ctx);
    }
    super::functions::user_first::eval(name, syntax, args, row, ctx)
}

fn is_tstz(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    ctx.is_timestamptz(e)
}

/// The answer to `name(args)` when a timestamptz argument decides it; none
/// for any other call.
#[inline(never)]
pub(super) fn zoned_call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let lower = name.to_ascii_lowercase();
    if !matches!(lower.as_str(), "date_part" | "age" | "date_bin")
        || !args.iter().any(|a| is_tstz(a, ctx))
    {
        return None;
    }
    let unknown_at = |i: usize| {
        matches!(&args[i], Expr::Literal(Literal::String(_)))
            && crate::default_text::overload_types(name, args.len(), i).contains(&1184)
    };
    if (0..args.len()).any(unknown_at) {
        let typed: Vec<Expr> = (0..args.len())
            .map(|i| {
                if unknown_at(i) {
                    Expr::Cast {
                        expr: alloc::boxed::Box::new(args[i].clone()),
                        target: CastTarget::Timestamptz,
                    }
                } else {
                    args[i].clone()
                }
            })
            .collect();
        return Some(super::eval_function_call_arm(name, &typed, row, ctx));
    }
    match (lower.as_str(), args) {
        ("date_part", [Expr::Literal(Literal::String(unit)), source]) => Some((|| {
            let field = spg_sql::parser::extract_field_named(unit);
            let v = eval_expr(source, row, ctx)?;
            let n = super::extract_from_value(&field, v, source, ctx)?;
            super::cast::cast_value(n, CastTarget::Float)
        })()),
        ("age", [a, b]) => Some((|| {
            let wall = |e: &Expr| -> Result<Value<'static>, EvalError> {
                Ok(match eval_expr(e, row, ctx)? {
                    Value::Timestamp(t) if is_tstz(e, ctx) => {
                        Value::Timestamp(t + ctx.session_tz_offset_at(t))
                    }
                    v => v,
                })
            };
            super::functions::apply_function("age", &[wall(a)?, wall(b)?], ctx)
        })()),
        _ => None,
    }
}

/// A call whose every argument is an untyped literal: a position its
/// overloads leave undecided is `function f(unknown, …) is not unique`, as
/// PostgreSQL 18.6 says of `age('2024-01-01')` or `to_char('2024-01-02',
/// 'YYYY')`. Polymorphic parameters, and overloads this table does not
/// list, keep the ordinary path.
#[inline(never)]
pub(super) fn unknown_call(name: &str, args: &[Expr]) -> Option<EvalError> {
    if args.is_empty()
        || !args
            .iter()
            .all(|a| matches!(a, Expr::Literal(Literal::String(_))))
    {
        return None;
    }
    let n = args.len();
    // a polymorphic or `any` parameter is resolved by other rules
    let pseudo = |t: &u32| {
        matches!(
            t,
            2276 | 2277 | 2283 | 2776 | 3500 | 3831 | 4537 | 4538 | 5077..=5080
        )
    };
    (0..n).find_map(|i| {
        let types = crate::default_text::overload_types(name, n, i);
        let undecided = !types.is_empty()
            && !types.iter().any(pseudo)
            && crate::default_text::argument_type(name, n, i).is_none()
            && types.iter().any(|t| *t != types[0]);
        undecided.then(|| EvalError::TypeMismatch {
            detail: alloc::format!(
                "function {name}({}) is not unique\nHINT:  Could not choose a best candidate \
                 function. You might need to add explicit type casts.",
                alloc::vec!["unknown"; n].join(", ")
            ),
        })
    })
}
