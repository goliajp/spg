//! Bind nested names to the joined row's already evaluated projection.
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use spg_sql::ast::{ColumnName, Expr, OrderBy, SelectStatement};
use spg_storage::ColumnSchema;

use crate::eval::EvalContext;
use crate::select::ProjectedItem;

use super::{Sources, ordinary_mysql_distinct_order};

const PROJECTION: &str = "\0projection";

pub(super) fn projected_column(name: String) -> ColumnName {
    let mut column = ColumnName::bare(name);
    column.qualifier = Some(PROJECTION.to_string());
    column
}

pub(crate) struct JoinAliases {
    pub(crate) order: Vec<OrderBy>,
    columns: Vec<ColumnSchema>,
}

impl JoinAliases {
    pub(crate) fn bind(
        stmt: &SelectStatement,
        order: &[OrderBy],
        projection: &[ProjectedItem],
        ctx: &EvalContext<'_>,
    ) -> Option<Self> {
        if !ctx.mysql_dialect || !ordinary_mysql_distinct_order(stmt) {
            return None;
        }
        let from = stmt.from.as_ref().filter(|from| !from.joins.is_empty())?;
        let sources = Sources::of(ctx.catalog?, from)?;
        let mut terms = order.to_vec();
        let mut changed = false;
        for term in &mut terms {
            if matches!(term.expr, Expr::Column(_)) {
                continue;
            }
            let _ = term.expr.for_each_node_mut::<()>(
                &mut |node| {
                    if let Expr::Column(column) = node
                        && let Some(name) = sources.nested_alias(&stmt.items, column)
                        && let Some(index) =
                            projection.iter().position(|item| item.output_name == name)
                    {
                        *node = projected_expr(index, &projection[index].expr);
                        changed = true;
                    }
                    Ok(())
                },
                &mut |_| Ok(()),
            );
        }
        changed.then(|| Self {
            order: terms,
            columns: ctx
                .columns
                .iter()
                .cloned()
                .chain(projection.iter().enumerate().map(|(index, item)| {
                    let mut column = item.to_column_schema();
                    column.name = format!("{PROJECTION}.{index}");
                    column
                }))
                .collect(),
        })
    }

    pub(crate) fn context<'a>(&'a self, base: &EvalContext<'a>) -> EvalContext<'a> {
        let mut context = base.clone();
        context.columns = &self.columns;
        context
    }
}

fn projected_expr(index: usize, selected: &Expr) -> Expr {
    let column = Expr::Column(projected_column(index.to_string()));
    if let Expr::Collate {
        collation, token, ..
    } = selected
    {
        Expr::Collate {
            expr: Box::new(column),
            collation: collation.clone(),
            token: *token,
        }
    } else {
        column
    }
}
