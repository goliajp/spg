//! MySQL legality rules for sorting an ordinary DISTINCT result.

mod join_aliases;
mod sources;

pub(crate) use join_aliases::{JoinAliases, requires_projected_sort};

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::Catalog;

use self::sources::{BindError, Sources};
use super::legality::{check_order_by_positions, named_item};
use crate::EngineError;

impl crate::Engine {
    /// Resolve ordinary DISTINCT sort terms at COM_STMT_PREPARE time.
    #[doc(hidden)]
    pub fn check_mysql_prepared_distinct_order(&self, stmt: &Statement) -> Result<(), EngineError> {
        if let Statement::Select(stmt) = stmt
            && let Some(result) = check(
                stmt,
                self.active_catalog(),
                self.session_param("spg.database"),
            )
        {
            return result;
        }
        Ok(())
    }
}

pub(super) fn ordinary_mysql_order(stmt: &SelectStatement) -> bool {
    !stmt.order_by.is_empty()
        && stmt.distinct_on.is_empty()
        && stmt.ctes.is_empty()
        && stmt.unions.is_empty()
        && !crate::aggregate::uses_aggregate(stmt)
        && !crate::window::select_has_window(stmt)
        && stmt
            .from
            .as_ref()
            .is_some_and(|from| from.joins.is_empty() || !sources::has_subquery(stmt))
}

/// A sort expression may refer to an output alias of a selected column.
pub(crate) fn bind_mysql_distinct_order_aliases(stmt: &mut SelectStatement, cat: &Catalog) {
    if !stmt.distinct || !ordinary_mysql_order(stmt) {
        return;
    }
    let Some(sources) = stmt.from.as_ref().and_then(|from| Sources::of(cat, from)) else {
        return;
    };
    let items = &stmt.items;
    for order in &mut stmt.order_by {
        if matches!(order.expr, Expr::Column(_)) {
            continue;
        }
        let _ = order.expr.for_each_node_mut::<()>(
            &mut |node| {
                if let Expr::Column(c) = node
                    && c.qualifier.is_none()
                    && !sources.has_name(&c.name)
                {
                    let mut aliases = items.iter().filter_map(|item| match item {
                        SelectItem::Expr {
                            expr,
                            alias: Some(alias),
                        } if alias.eq_ignore_ascii_case(&c.name) => Some(expr),
                        _ => None,
                    });
                    if let (Some(expr @ Expr::Column(_)), None) = (aliases.next(), aliases.next()) {
                        *node = expr.clone();
                    }
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
}

/// MySQL can sort distinct rows by an expression over the selected columns.
pub(super) fn check(
    stmt: &SelectStatement,
    cat: &Catalog,
    database: Option<&str>,
) -> Option<Result<(), EngineError>> {
    if !stmt.distinct || !ordinary_mysql_order(stmt) {
        return None;
    }
    let sources = stmt.from.as_ref().and_then(|from| Sources::of(cat, from))?;
    if let Err(error) = check_order_by_positions(stmt) {
        return Some(Err(error));
    }
    for (index, order) in stmt.order_by.iter().enumerate() {
        match check_term(stmt, order, &sources) {
            Ok(()) => {}
            Err(BindError::Unresolved) => return None,
            Err(BindError::Diagnostic(error)) => return Some(Err(error)),
            Err(BindError::Unselected(column)) => {
                let position = index + 1;
                let reference = sources.reference(column, database);
                return Some(Err(EngineError::Unsupported(alloc::format!(
                    "Expression #{position} of ORDER BY clause is not in SELECT list, references column '{reference}' which is not in SELECT list; this is incompatible with DISTINCT"
                ))));
            }
        }
    }
    Some(Ok(()))
}

fn check_term(
    stmt: &SelectStatement,
    order: &spg_sql::ast::OrderBy,
    sources: &Sources<'_>,
) -> Result<(), BindError> {
    if matches!(order.expr, Expr::Literal(Literal::Integer(_)))
        || (order.collation.is_none() && named_item(stmt, &order.expr).is_some())
    {
        return Ok(());
    }
    if !sources.is_joined() && lists_expression(stmt, order, sources, &order.expr) {
        return Ok(());
    }
    let aliases = if sources.is_joined() && !matches!(order.expr, Expr::Column(_)) {
        &stmt.items[..]
    } else {
        &[]
    };
    let (expression, columns) = sources.bind_term(&order.expr, aliases)?;
    if sources.is_joined() && lists_expression(stmt, order, sources, &expression) {
        return Ok(());
    }
    let selected = |column| {
        stmt.items.iter().any(|item| match item {
            SelectItem::Wildcard => true,
            SelectItem::QualifiedWildcard(q) => sources.qualifier_matches(column, q),
            SelectItem::Expr {
                expr: Expr::Column(c),
                ..
            } => sources.column(c).ok() == Some(column),
            _ => false,
        })
    };
    if let Some(column) = columns.into_iter().find(|&column| !selected(column)) {
        return Err(BindError::Unselected(column));
    }
    Ok(())
}

fn lists_expression(
    stmt: &SelectStatement,
    order: &spg_sql::ast::OrderBy,
    sources: &Sources<'_>,
    expression: &Expr,
) -> bool {
    stmt.items.iter().any(|item| match item {
        SelectItem::Expr { expr, .. } => match &order.collation {
            None => sources.same_expression(expr, expression),
            Some(name) => matches!(expr, Expr::Collate { expr, collation, .. }
                if collation.eq_ignore_ascii_case(name) && sources.same_expression(expr, expression)),
        },
        _ => false,
    })
}
