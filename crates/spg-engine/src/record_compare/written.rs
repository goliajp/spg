//! Comparing records an expression writes: an untyped string or NULL a
//! `ROW(…)` holds is `unknown`, which its value does not tell.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{Row, Value};

use super::{Fields, Types, apply, orders, records};
use crate::eval::{EvalContext, EvalError, eval_expr};

fn row_call(e: &Expr) -> Option<&[Expr]> {
    match e {
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("row") => Some(args),
        _ => None,
    }
}

/// Whether `e` writes a record, or an array whose first record it writes.
fn writes_record(e: &Expr) -> bool {
    match e {
        Expr::Array(items) => items.iter().any(|i| row_call(i).is_some()),
        _ => row_call(e).is_some(),
    }
}

/// Whether a comparison of `l` and `r` needs the field types their
/// expressions declare: an untyped string a `ROW` holds is `unknown`, which
/// its value does not tell.
pub(crate) fn written(op: BinOp, l: &Expr, r: &Expr) -> bool {
    (writes_record(l) || writes_record(r)) && !matches!(op, BinOp::And | BinOp::Or | BinOp::Concat)
}

/// The key of the user type `e` is of.
fn user_type(e: &Expr, cat: &spg_storage::Catalog, ctx: &EvalContext<'_>) -> Option<String> {
    let user = crate::column_type::projected_user_type(Some(cat), e, ctx.columns);
    (user.enum_type.or(user.domain_type))
        .or(user.composite_type)
        .or(user.range_type)
}

/// The field types of the record `e` is.
fn fields(e: &Expr, ctx: &EvalContext<'_>) -> Fields {
    let name = crate::conversions::pg_type_name_for_error;
    if let Some(args) = row_call(e) {
        return (args.iter())
            .map(|a| {
                if crate::eval::is_unknown_string_literal(a)
                    || matches!(a, Expr::Literal(Literal::Null))
                {
                    return Some("unknown".into());
                }
                if let Some(cat) = ctx.catalog
                    && let Some(key) = user_type(a, cat, ctx)
                {
                    return Some(crate::user_type_arrays::typeof_shown(cat, &key));
                }
                crate::describe::describe_expr_type(a, ctx.columns).map(name)
            })
            .collect();
    }
    let declared = |cat: &spg_storage::Catalog| {
        let key = user_type(e, cat, ctx)?;
        let def = cat.composite_types().get(&key)?.clone();
        let shown = |key: &String| crate::user_type_arrays::typeof_shown(cat, key);
        Some(
            (def.fields.iter().zip(&def.field_user_types))
                .map(|((_, t), user)| Some(user.as_ref().map_or_else(|| name(*t), shown)))
                .collect(),
        )
    };
    ctx.catalog.and_then(declared).unwrap_or_default()
}

fn types(e: &Expr, ctx: &EvalContext<'_>) -> Types {
    Types(match e {
        Expr::Array(items) => items.iter().map(|i| fields(i, ctx)).collect(),
        _ => alloc::vec![fields(e, ctx)],
    })
}

/// `lhs op rhs` where one side writes a record.
#[inline(never)]
pub(crate) fn binary(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if let Some(e) = crate::row_compare::kept(op, lhs, rhs) {
        return crate::row_compare::eval(e, row, ctx);
    }
    let (l, r) = (eval_expr(lhs, row, ctx)?, eval_expr(rhs, row, ctx)?);
    match apply(op, (&l, &types(lhs, ctx)), (&r, &types(rhs, ctx))) {
        Some(done) => done,
        None => crate::eval::apply_binary(op, l, r),
    }
}

/// The element comparison `expr op ANY / ALL (array)` makes refused, where
/// one side writes a record: the comparisons are made again by value.
#[inline(never)]
pub(crate) fn check_any_all(
    op: BinOp,
    (expr, v): (&Expr, &Value<'static>),
    (array, items): (&Expr, &Value<'static>),
    ctx: &EvalContext<'_>,
) -> Result<(), EvalError> {
    let (Value::Composite(x), Value::RecordArray(items)) = (v, items) else {
        return Ok(());
    };
    let (tx, ty) = (fields(expr, ctx), types(array, ctx));
    for (i, item) in items.iter().enumerate() {
        if let Value::Composite(y) = item {
            records(x, &tx, y, &ty.at(i), orders(op))?;
        }
    }
    Ok(())
}

/// Two written constants are compared while planning, before a row is read.
pub(crate) fn refuse_constants(op: BinOp, lhs: &Expr, rhs: &Expr) -> Result<(), EvalError> {
    if !written(op, lhs, rhs)
        || crate::row_compare::kept(op, lhs, rhs).is_some()
        || !constant(lhs)
        || !constant(rhs)
    {
        return Ok(());
    }
    let ctx = EvalContext::new(&[], None);
    let row = Row::new(Vec::new());
    let (l, r) = (eval_expr(lhs, &row, &ctx)?, eval_expr(rhs, &row, &ctx)?);
    match apply(op, (&l, &types(lhs, &ctx)), (&r, &types(rhs, &ctx))) {
        Some(Err(e)) => Err(e),
        _ => Ok(()),
    }
}

fn constant(e: &Expr) -> bool {
    let leaf = crate::eval::compiled::constant_expr;
    match e {
        Expr::Array(items) => items.iter().all(constant),
        _ => row_call(e).map_or_else(|| leaf(e), |args| args.iter().all(leaf)),
    }
}

/// The `ROW(…)` a record's value comes back as: its text fields are text,
/// which an untyped string in a `ROW` is not.
pub(crate) fn rebuilt(fields: Vec<(String, Value<'static>)>) -> Result<Expr, crate::EngineError> {
    let field = |(_, v): (String, Value<'static>)| {
        let text = matches!(v, Value::Text(_));
        let e = crate::substitute::value_to_literal_expr(v)?;
        Ok(if text {
            Expr::Cast {
                expr: alloc::boxed::Box::new(e),
                target: spg_sql::ast::CastTarget::Text,
            }
        } else {
            e
        })
    };
    Ok(Expr::FunctionCall {
        syntax: spg_sql::ast::CallSyntax::Written,
        name: String::from("row"),
        args: (fields.into_iter().map(field)).collect::<Result<_, crate::EngineError>>()?,
    })
}
