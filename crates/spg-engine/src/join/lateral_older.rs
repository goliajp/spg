//! A LATERAL subquery run read-only, as this release runs it or, while an
//! older release's log is replayed, as that release ran it.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{Expr, FromClause, SelectItem, SelectStatement, TableRef};
use spg_storage::{ColumnSchema, DataType};

use super::synth_lateral_col_name;
use crate::{CancelToken, Engine, EngineError, QueryResult};

fn text(name: String) -> ColumnSchema {
    ColumnSchema::new(name, DataType::Text, true)
}

impl Engine {
    /// The inner LATERAL subquery run read-only; it fails where it reads an outer column.
    pub(super) fn run_lateral_readonly(
        &self,
        inner: &SelectStatement,
    ) -> Result<QueryResult, EngineError> {
        if crate::replay_mode::older_release() {
            return self.exec_bare_select_cancel(inner, CancelToken::none());
        }
        // the bare path runs no WITH clause, DISTINCT ON, subquery or row count to evaluate
        let bare = inner.ctes.is_empty()
            && inner.unions.is_empty()
            && inner.distinct_on.is_empty()
            && !crate::limit_expr::reads_open(inner);
        if bare && !crate::subquery::expr_tree_has_subquery(inner) {
            self.exec_bare_select_cancel(inner, CancelToken::none())
        } else {
            self.exec_select_cancel(inner, CancelToken::none())
        }
    }

    /// A LATERAL subquery's columns: `probe` is `written` with its outer
    /// stars spelled out, `outer` the columns it can read.
    pub(super) fn lateral_schema(
        &self,
        written: &SelectStatement,
        probe: &SelectStatement,
        outer: &[ColumnSchema],
    ) -> Result<Vec<ColumnSchema>, EngineError> {
        if !crate::replay_mode::older_release() {
            return self.lateral_probe_schema(probe, outer);
        }
        match self.run_lateral_readonly(written) {
            Ok(QueryResult::Rows { columns, .. }) => Ok(columns),
            _ => Ok(self.lateral_columns_as_older_release(written)),
        }
    }

    /// Whether the derived table `body` runs once for the join rather than
    /// once per left row.
    pub(super) fn runs_whole(
        &self,
        body: &SelectStatement,
        from: &FromClause,
        outer: &[ColumnSchema],
    ) -> bool {
        if crate::replay_mode::older_release() {
            return super::is_constant_values_derived(body)
                || (reads_stored_tables_only(body, self.active_catalog())
                    && !names_outer_qualifier(body));
        }
        super::is_constant_values_derived(body)
            || (super::derived_is_plain_table_select(body, self.active_catalog())
                && !crate::aggregate::outer_aggregates::reads_outside(body, self.scope_names()))
            || super::outer_reads::runs_once(body, from, outer)
    }

    /// What 9.1.0 took for the columns of a LATERAL subquery its probe could not run.
    fn lateral_columns_as_older_release(&self, inner: &SelectStatement) -> Vec<ColumnSchema> {
        if let ([SelectItem::Wildcard], Some(from)) = (inner.items.as_slice(), &inner.from)
            && from.joins.is_empty()
            && let Some(cols) = self.item_columns_as_older_release(&from.primary)
        {
            return cols;
        }
        (inner.items.iter().enumerate())
            .map(|(i, item)| match item {
                SelectItem::Expr { alias: Some(a), .. } => text(a.clone()),
                SelectItem::Expr { expr, .. } => text(synth_lateral_col_name(expr, i)),
                SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                    text(alloc::format!("col{i}"))
                }
            })
            .collect()
    }

    /// The columns 9.1.0 knew of a lone FROM item read by `*`.
    fn item_columns_as_older_release(&self, t: &TableRef) -> Option<Vec<ColumnSchema>> {
        if t.unnest_expr.is_some() || t.generate_series_args.is_some() {
            return Some(series_columns_as_older_release(t));
        }
        if let Some(jt) = t.json_table.as_deref() {
            return Some(crate::select::json_table_schema_pub(&jt.columns));
        }
        let (name, _) = t.table_fn_call.as_deref()?;
        // the two built-ins 9.1.0 knew the columns of
        if ["pg_get_sequence_data", "pg_options_to_table"]
            .iter()
            .any(|f| name.eq_ignore_ascii_case(f))
            && let Some(cols) = crate::table_fn_shape::columns(&name.to_ascii_lowercase())
        {
            return Some(cols);
        }
        let named = self.active_catalog().functions_named(name);
        let def = named.first()?;
        let declared = def.returns.trim();
        if declared.to_ascii_uppercase().starts_with("TABLE(") {
            let cols = declared["TABLE(".len()..declared.len() - 1].split(',');
            return Some(
                cols.map(|d| text(d.split_whitespace().next().unwrap_or("col").to_string()))
                    .collect(),
            );
        }
        let column = t.alias.clone().unwrap_or_else(|| name.clone());
        Some(alloc::vec![text(column)])
    }
}

/// The columns 9.1.0 gave `unnest` and `generate_series`.
fn series_columns_as_older_release(t: &TableRef) -> Vec<ColumnSchema> {
    let elem = if t.generate_series_args.is_some() {
        DataType::BigInt
    } else {
        DataType::Text
    };
    let first = (t.unnest_column_aliases.first().cloned())
        .or_else(|| t.alias.clone())
        .unwrap_or_else(|| t.name.clone());
    let mut out = alloc::vec![ColumnSchema::new(first, elem, true)];
    if t.with_ordinality {
        let ord =
            (t.unnest_column_aliases.get(1).cloned()).unwrap_or_else(|| "ordinality".to_string());
        out.push(ColumnSchema::new(ord, DataType::BigInt, false));
    }
    out
}

/// Whether every FROM item of `s` is a stored table, looked up as 9.1.0 did.
fn reads_stored_tables_only(s: &SelectStatement, cat: &crate::Catalog) -> bool {
    let stored = |t: &TableRef| {
        t.unnest_expr.is_none()
            && t.generate_series_args.is_none()
            && t.lateral_subquery.is_none()
            && if t.qualified {
                cat.get_written(&t.name, true).is_some()
            } else {
                // falls back to a table off the search path, which `get_written` does not
                cat.get(&t.name).is_some()
            }
    };
    s.from
        .as_ref()
        .is_some_and(|f| stored(&f.primary) && f.joins.iter().all(|j| stored(&j.table)))
}

/// Whether 9.1.0 took `s` to read the left row: a qualifier no FROM item
/// answers to. It looked at no bare name, row count, nested subquery or
/// ordered aggregate's FILTER.
fn names_outer_qualifier(s: &SelectStatement) -> bool {
    let Some(from) = &s.from else {
        return false;
    };
    let own: Vec<&str> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .flat_map(|t| t.alias.as_deref().into_iter().chain([t.name.as_str()]))
        .filter(|n| !n.is_empty())
        .collect();
    let items = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    items
        .chain(&s.where_)
        .chain(from.joins.iter().filter_map(|j| j.on.as_ref()))
        .chain(s.group_by.iter().flatten())
        .chain(&s.having)
        .chain(s.order_by.iter().map(|o| &o.expr))
        .any(|e| names_other_than(e, &own))
}

fn names_other_than(e: &Expr, own: &[&str]) -> bool {
    let mut e = e.clone();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::AggregateOrdered { filter, .. } = n {
                *filter = None;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    let mut outer = false;
    crate::expr_analysis::visit_expr_columns_and_subqueries(
        &e,
        &mut |c| {
            outer |= c.qualifier.as_deref().is_some_and(|q| {
                !own.iter()
                    .any(|n| crate::subquery::relation_name_matches(q, n))
            });
        },
        &mut |_| {},
    );
    outer
}
