//! MySQL legality rules for sorting an ordinary DISTINCT result.

use spg_sql::ast::{ColumnName, Expr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::ColumnSchema;

use super::legality::{check_order_by_positions, named_item};

impl crate::Engine {
    /// Resolve ordinary DISTINCT sort terms at COM_STMT_PREPARE time.
    #[doc(hidden)]
    pub fn check_mysql_prepared_distinct_order(
        &self,
        stmt: &Statement,
    ) -> Result<(), crate::EngineError> {
        if let Statement::Select(stmt) = stmt
            && ordinary_mysql_distinct_order(stmt)
        {
            let cols = crate::select::from_columns(self.active_catalog(), stmt);
            if let Some(result) = check(stmt, &cols, self.session_param("spg.database")) {
                return result;
            }
        }
        Ok(())
    }
}

fn ordinary_mysql_distinct_order(stmt: &SelectStatement) -> bool {
    stmt.distinct
        && !stmt.order_by.is_empty()
        && stmt.distinct_on.is_empty()
        && stmt.ctes.is_empty()
        && stmt.unions.is_empty()
        && !crate::aggregate::uses_aggregate(stmt)
        && !crate::window::select_has_window(stmt)
        && stmt.from.as_ref().is_some_and(|from| from.joins.is_empty())
}

/// A sort expression may refer to an output alias of a selected column.
pub(crate) fn bind_mysql_distinct_order_aliases(
    stmt: &mut SelectStatement,
    cat: &spg_storage::Catalog,
) {
    if !ordinary_mysql_distinct_order(stmt) {
        return;
    }
    let cols = crate::select::from_columns(cat, stmt);
    if cols.is_empty() {
        return;
    }
    for order in &mut stmt.order_by {
        if matches!(order.expr, Expr::Column(_)) {
            continue;
        }
        let _ = order.expr.for_each_node_mut::<()>(
            &mut |node| {
                if let Expr::Column(c) = node
                    && c.qualifier.is_none()
                    && !cols
                        .iter()
                        .any(|col| col.name.eq_ignore_ascii_case(&c.name))
                {
                    let mut aliases = stmt.items.iter().filter_map(|item| match item {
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
    cols: &[ColumnSchema],
    database: Option<&str>,
) -> Option<Result<(), crate::EngineError>> {
    if !ordinary_mysql_distinct_order(stmt) || cols.is_empty() {
        return None;
    }
    let from = stmt.from.as_ref()?;
    let table = &from.primary;
    let table_name = spg_sql::namespace::bare_of(&table.name);
    let alias = table.alias.as_deref().unwrap_or(table_name);
    let column = |c: &ColumnName| {
        if c.qualifier
            .as_deref()
            .is_some_and(|q| !q.eq_ignore_ascii_case(alias))
        {
            return None;
        }
        cols.iter()
            .position(|col| col.name.eq_ignore_ascii_case(&c.name))
    };
    let selected = |index| {
        stmt.items.iter().any(|item| match item {
            SelectItem::Wildcard => true,
            SelectItem::QualifiedWildcard(q) => q.eq_ignore_ascii_case(alias),
            SelectItem::Expr {
                expr: Expr::Column(c),
                ..
            } => column(c) == Some(index),
            _ => false,
        })
    };

    if let Err(error) = check_order_by_positions(stmt) {
        return Some(Err(error));
    }
    for (index, order) in stmt.order_by.iter().enumerate() {
        if matches!(order.expr, Expr::Literal(Literal::Integer(_)))
            || (order.collation.is_none() && named_item(stmt, &order.expr).is_some())
        {
            continue;
        }
        if stmt.items.iter().any(|item| match item {
            SelectItem::Expr { expr, .. } => match &order.collation {
                None => expr == &order.expr,
                Some(name) => matches!(expr, Expr::Collate { expr, collation, .. }
                    if expr.as_ref() == &order.expr && collation.eq_ignore_ascii_case(name)),
            },
            _ => false,
        }) {
            continue;
        }
        let mut expression = order.expr.clone();
        let result = expression.for_each_node_mut(
            &mut |node| {
                if let Expr::Column(c) = node {
                    match column(c) {
                        Some(i) if selected(i) => {}
                        Some(i) => return Err(Some(i)),
                        None => return Err(None),
                    }
                }
                Ok(())
            },
            &mut |_| Err(None),
        );
        if let Err(failure) = result {
            let col = &cols[failure?].name;
            let db = spg_sql::namespace::database_of(&table.name).or(database);
            let reference = match db {
                Some(db) => alloc::format!("{db}.{alias}.{col}"),
                None => alloc::format!("{alias}.{col}"),
            };
            let position = index + 1;
            return Some(Err(crate::EngineError::Unsupported(alloc::format!(
                "Expression #{position} of ORDER BY clause is not in SELECT list, references column '{reference}' which is not in SELECT list; this is incompatible with DISTINCT"
            ))));
        }
    }
    Some(Ok(()))
}
