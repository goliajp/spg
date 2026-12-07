//! Bind sort and projection references to positions in the FROM columns.

use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};
use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, SelectStatement, TableRef};
use spg_sql::namespace::{bare_of, database_of};
use spg_storage::{Catalog, ColumnSchema};

use crate::EngineError;
use crate::eval::{EvalContext, EvalError, locate_column};

pub(super) enum BindError {
    Unresolved,
    Diagnostic(EngineError),
    Unselected(usize),
}

pub(super) struct Sources<'a> {
    columns: Cow<'a, [ColumnSchema]>,
    sources: Vec<(&'a TableRef, usize)>,
}

impl<'a> Sources<'a> {
    pub(super) fn of(cat: &'a Catalog, from: &'a FromClause) -> Option<Self> {
        if from.joins.is_empty() {
            let columns = crate::describe::columns::item_columns(cat, &from.primary)?;
            return (!columns.is_empty()).then_some(Self {
                columns,
                sources: alloc::vec![(&from.primary, 0)],
            });
        }
        if from
            .joins
            .iter()
            .any(|j| j.natural || j.using_cols.is_some())
        {
            return None;
        }
        let mut sources = Vec::new();
        let mut columns = Vec::new();
        for table in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            if !table.names_a_relation() || cat.view_written(&table.name, table.qualified).is_some()
            {
                return None;
            }
            let cols = crate::describe::columns::item_columns(cat, table)?;
            sources.push((table, columns.len()));
            columns.extend(cols.iter().cloned().map(|mut col| {
                col.name = format!("{}.{}", qualifier(table), col.name);
                col
            }));
        }
        Some(Self {
            columns: Cow::Owned(columns),
            sources,
        })
    }

    pub(super) fn is_joined(&self) -> bool {
        self.sources.len() > 1
    }

    fn source(&self, column: usize) -> &TableRef {
        let source = self.sources.partition_point(|(_, start)| *start <= column) - 1;
        self.sources[source].0
    }

    pub(super) fn qualifier_matches(&self, column: usize, name: &str) -> bool {
        qualifier(self.source(column)).eq_ignore_ascii_case(name)
    }

    pub(super) fn has_name(&self, name: &str) -> bool {
        self.columns
            .iter()
            .enumerate()
            .any(|(i, col)| self.column_name(i, col).eq_ignore_ascii_case(name))
    }

    fn column_name<'c>(&self, index: usize, column: &'c ColumnSchema) -> &'c str {
        if self.is_joined() {
            &column.name[qualifier(self.source(index)).len() + 1..]
        } else {
            &column.name
        }
    }

    pub(super) fn reference(&self, index: usize, database: Option<&str>) -> String {
        let table = self.source(index);
        let alias = qualifier(table);
        let column = self.column_name(index, &self.columns[index]);
        match database_of(&table.name).or(database) {
            Some(db) => format!("{db}.{alias}.{column}"),
            None => format!("{alias}.{column}"),
        }
    }

    pub(super) fn column(&self, c: &ColumnName) -> Result<usize, BindError> {
        if !self.is_joined() {
            return self
                .columns
                .iter()
                .enumerate()
                .position(|(i, col)| {
                    c.qualifier
                        .as_deref()
                        .is_none_or(|q| self.qualifier_matches(i, q))
                        && col.name.eq_ignore_ascii_case(&c.name)
                })
                .ok_or(BindError::Unresolved);
        }
        let mut context = EvalContext::new(&self.columns, None);
        context.mysql_dialect = true;
        match locate_column(c, &context) {
            Ok(Some(pos)) => Ok(pos),
            Ok(None) => Err(BindError::Unresolved),
            Err(EvalError::TypeMismatch { .. }) => {
                Err(BindError::Diagnostic(EngineError::Unsupported(format!(
                    "Column '{}' in order clause is ambiguous",
                    c.name
                ))))
            }
            Err(_) => {
                let shown = match &c.qualifier {
                    Some(q) => format!("{q}.{}", c.name),
                    None => c.name.clone(),
                };
                Err(BindError::Diagnostic(EngineError::Unsupported(format!(
                    "Unknown column '{shown}' in 'order clause'"
                ))))
            }
        }
    }

    pub(super) fn nested_alias<'i>(
        &self,
        items: &'i [SelectItem],
        column: &ColumnName,
    ) -> Option<&'i str> {
        if items.is_empty() || column.qualifier.is_some() || self.has_name(&column.name) {
            return None;
        }
        items.iter().find_map(|item| match item {
            SelectItem::Expr {
                alias: Some(alias), ..
            } if alias.eq_ignore_ascii_case(&column.name) => Some(alias.as_str()),
            _ => None,
        })
    }

    pub(super) fn bind_term(
        &self,
        expr: &Expr,
        aliases: &[SelectItem],
    ) -> Result<(Expr, Vec<usize>), BindError> {
        let mut bound = expr.clone();
        let mut columns = Vec::new();
        bound.for_each_node_mut(
            &mut |node| {
                if let Expr::Column(c) = node {
                    if let Some(alias) = self.nested_alias(aliases, c) {
                        *c = super::join_aliases::projected_column(alias.to_string());
                        return Ok(());
                    }
                    let position = self.column(c)?;
                    columns.push(position);
                    if self.is_joined() {
                        *c = ColumnName::bare(position.to_string());
                    }
                }
                Ok(())
            },
            &mut |_| Err(BindError::Unresolved),
        )?;
        Ok((bound, columns))
    }

    pub(super) fn same_expression(&self, selected: &Expr, bound: &Expr) -> bool {
        if self.is_joined() {
            self.bind_term(selected, &[])
                .is_ok_and(|(expr, _)| expr == *bound)
        } else {
            selected == bound
        }
    }
}

fn qualifier(table: &TableRef) -> &str {
    table
        .alias
        .as_deref()
        .unwrap_or_else(|| bare_of(&table.name))
}

pub(super) fn has_subquery(stmt: &SelectStatement) -> bool {
    let mut found = false;
    for expr in crate::uncorrelated::own_exprs_iter(stmt) {
        crate::expr_analysis::visit_expr_columns_and_subqueries(expr, &mut |_| {}, &mut |_| {
            found = true;
        });
    }
    found
}
