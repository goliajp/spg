use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::Row;

use crate::eval::{EvalContext, EvalError};
use crate::{Engine, EngineError};

use super::{binary, int, signature};

pub(crate) fn check_select(engine: &Engine, select: &SelectStatement) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    for inner in inner_selects(select) {
        check_select(engine, inner)?;
    }
    let mut scope = None;
    for expr in expressions(select) {
        expr.for_each_node(
            &mut |node| {
                let Expr::FunctionCall { name, args, .. } = node else {
                    return Ok(());
                };
                let Some((name, min, max)) = signature(name) else {
                    return Ok(());
                };
                if !(min..=max).contains(&args.len()) {
                    return Ok(());
                }
                let cols = scope.get_or_insert_with(|| {
                    crate::describe::columns::named(engine.active_catalog(), select)
                });
                let ctx = engine.ev_ctx(cols, None);
                super::shaped::declared(name, args, &ctx)
                    .unwrap_or_else(|| binary::check_declared(name, args, &ctx))
                    .and_then(|()| check_return_option(name, args, &ctx))
                    .map_err(EngineError::Eval)
            },
            &mut |_| Ok(()),
        )?;
    }
    Ok(())
}

/// A constant return option of regexp_instr other than 0 or 1 is an error
/// before any row is read, even when no row comes.
fn check_return_option(name: &str, args: &[Expr], ctx: &EvalContext<'_>) -> Result<(), EvalError> {
    let Some(option) = args.get(4).filter(|_| name == "regexp_instr") else {
        return Ok(());
    };
    if !crate::eval::functions::sql_frame::is_constant_arg(option) {
        return Ok(());
    }
    let value = crate::eval::eval_expr(option, &Row::new(alloc::vec::Vec::new()), ctx)?;
    if value.is_null() || matches!(int(&value), 0 | 1) {
        return Ok(());
    }
    Err(super::bad_return_option())
}

/// The queries of `select`'s derived tables, WITH and UNION, each checked
/// with its own columns before a row is read.
fn inner_selects(select: &SelectStatement) -> impl Iterator<Item = &SelectStatement> {
    let derived = (select.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .filter_map(|t| t.lateral_subquery.as_deref());
    let ctes = select.ctes.iter().filter_map(|c| c.body.as_select());
    derived
        .chain(ctes)
        .chain(select.unions.iter().map(|(_, u)| u))
}

pub(crate) fn expressions(select: &SelectStatement) -> impl Iterator<Item = &Expr> {
    let projections = select.items.iter().filter_map(|item| match item {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let joins = select
        .from
        .iter()
        .flat_map(|from| from.joins.iter().filter_map(|join| join.on.as_ref()));
    projections
        .chain(joins)
        .chain(&select.where_)
        .chain(select.group_by.iter().flatten())
        .chain(&select.having)
        .chain(select.order_by.iter().map(|key| &key.expr))
}
