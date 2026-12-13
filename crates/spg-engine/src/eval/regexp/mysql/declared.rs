use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

use super::{binary, signature};

pub(crate) fn check_select(engine: &Engine, select: &SelectStatement) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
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
                binary::check_declared(name, args, &engine.ev_ctx(cols, None))
                    .map_err(EngineError::Eval)
            },
            &mut |_| Ok(()),
        )?;
    }
    Ok(())
}

fn expressions(select: &SelectStatement) -> impl Iterator<Item = &Expr> {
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
