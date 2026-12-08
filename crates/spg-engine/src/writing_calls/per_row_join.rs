//! The per-row run (see `per_row`) for a SELECT over a join or several FROM
//! items: a first query reads every column of every item, each named
//! `__cN`, the calls run row by row, and the statement then reads a VALUES
//! table of those rows, each of its column references renamed to its
//! `__cN`. A shape this cannot rename surely (a `*`, a bare name two items
//! share, a filter that itself writes) is left as it was.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement};

use super::per_row::Rows;
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// Each column reference in `e` renamed to its `__cN` among `cols` (the
/// FROM items' aliases and column names); a bare join key (`keys`) is the
/// left item's. `false` when a reference is ambiguous.
fn rename(e: &mut Expr, cols: &[(String, String)], keys: &[String]) -> bool {
    let mut sure = true;
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        let Expr::Column(c) = n else {
            return false;
        };
        let mut hits = cols.iter().enumerate().filter(|(_, (a, name))| {
            name.eq_ignore_ascii_case(&c.name)
                && c.qualifier
                    .as_deref()
                    .is_none_or(|q| q.eq_ignore_ascii_case(a))
        });
        let key = c.qualifier.is_none() && keys.iter().any(|k| k.eq_ignore_ascii_case(&c.name));
        match (hits.next(), hits.next()) {
            (Some((i, _)), None) => *n = Expr::Column(ColumnName::bare(alloc::format!("__c{i}"))),
            (Some((i, _)), Some(_)) if key => {
                *n = Expr::Column(ColumnName::bare(alloc::format!("__c{i}")));
            }
            (Some(_), Some(_)) => sure = false,
            _ => {}
        }
        true
    });
    sure
}

impl Engine {
    /// Each FROM item's alias and column names, and the USING / NATURAL
    /// keys, which a bare name reads off the left item. `None` for an item
    /// whose columns cannot be listed, or a RIGHT or FULL join, which would
    /// need the right item's key or both merged.
    fn join_columns(
        &self,
        from: &spg_sql::ast::FromClause,
    ) -> Option<(Vec<(String, String)>, Vec<String>)> {
        use spg_sql::ast::JoinKind;
        let mirrored = |j: &spg_sql::ast::FromJoin| {
            matches!(
                j.kind,
                JoinKind::Right | JoinKind::FullOuter | JoinKind::Semi
            )
        };
        if from.joins.iter().any(mirrored) {
            return None;
        }
        let mut keys: Vec<String> = from
            .joins
            .iter()
            .flat_map(|j| j.using_cols.iter().flatten().cloned())
            .collect();
        let mut cols: Vec<(String, String)> = Vec::new();
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            let alias = t
                .alias
                .clone()
                .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&t.name)));
            let typing = crate::describe_sample::Typing::Static;
            let of = crate::describe::relation_columns(t, self.active_catalog(), typing, &[], 0)?;
            cols.extend(of.into_iter().map(|c| (alias.clone(), c.name)));
        }
        if from.joins.iter().any(|j| j.natural) {
            let mut seen: Vec<&str> = Vec::new();
            for (_, c) in &cols {
                if seen.contains(&c.as_str()) {
                    keys.push(c.clone());
                }
                seen.push(c);
            }
        }
        Some((cols, keys))
    }

    /// `s`, a SELECT over a join, with each call in its output to a function
    /// that writes run once per joined row.
    pub(super) fn resolve_writing_calls_joined(
        &mut self,
        s: &mut SelectStatement,
    ) -> Result<(), EngineError> {
        let Some(from) = &s.from else {
            return Ok(());
        };
        let writes = |e: &Expr| {
            let mut found = false;
            let mut probe = e.clone();
            crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
                found |= self.is_writing_call(n);
                found
            });
            found
        };
        let in_items = s
            .items
            .iter()
            .any(|i| matches!(i, SelectItem::Expr { expr, .. } if writes(expr)));
        let grouped = s.group_by.iter().flatten().chain(s.having.as_ref());
        let calls_any = in_items
            || grouped
                .chain(s.order_by.iter().map(|o| &o.expr))
                .any(writes);
        let plain = s.items.iter().all(|i| matches!(i, SelectItem::Expr { .. }));
        if !calls_any || !plain || s.where_.as_ref().is_some_and(writes) {
            return Ok(());
        }
        let Some((cols, keys)) = self.join_columns(from) else {
            return Ok(());
        };
        let mut q = s.clone();
        let mut calls: Vec<Expr> = Vec::new();
        let mut sure = true;
        for item in &mut q.items {
            let SelectItem::Expr { expr, alias } = item else {
                continue;
            };
            if alias.is_none() {
                *alias = spg_sql::ast::figure_column_name(expr);
            }
        }
        // a call written again (an ORDER BY naming an output) is the same call
        let rest = q.order_by.iter_mut().map(|o| &mut o.expr);
        let rest = rest
            .chain(q.group_by.iter_mut().flatten())
            .chain(q.having.as_mut());
        let items = q.items.iter_mut().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        for e in items.chain(rest) {
            crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
                if !self.is_writing_call(n) {
                    return false;
                }
                let at = calls.iter().position(|c| c == n).unwrap_or_else(|| {
                    calls.push(n.clone());
                    calls.len() - 1
                });
                *n = Expr::Column(ColumnName::bare(alloc::format!("__w{at}")));
                true
            });
            sure &= rename(e, &cols, &keys);
        }
        for c in &mut calls {
            sure &= rename(c, &cols, &keys);
        }
        if !sure {
            return Ok(());
        }
        // PG evaluates an output a sort does not need after the sort and its
        // LIMIT, so the calls run for the rows that are kept
        let folds = s.items.iter().any(|i| match i {
            SelectItem::Expr { expr, .. } => crate::aggregate::contains_aggregate(expr),
            _ => false,
        });
        let after_limit = s.group_by.is_none()
            && s.having.is_none()
            && !s.distinct
            && !folds
            && !s.order_by.iter().any(|o| writes(&o.expr))
            && !super::correlated::run_before_sort(s, &calls);
        let mut source = SelectStatement {
            items: (0..cols.len())
                .map(|i| SelectItem::Expr {
                    expr: Expr::Column(ColumnName {
                        qualifier: Some(cols[i].0.clone()),
                        ..ColumnName::bare(cols[i].1.clone())
                    }),
                    alias: Some(alloc::format!("__c{i}")),
                })
                .collect(),
            from: q.from.take(),
            where_: q.where_.take(),
            ..SelectStatement::default()
        };
        if after_limit {
            source.order_by = s.order_by.clone();
            source.limit = super::per_row::rows_read(s);
        }
        let QueryResult::Rows { rows, .. } =
            self.exec_select_cancel(&source, CancelToken::none())?
        else {
            return Ok(());
        };
        if rows.is_empty() {
            // no joined row, so no call: each reads NULL over an empty scan
            s.where_ = Some(Expr::Literal(spg_sql::ast::Literal::Bool(false)));
            for item in &mut s.items {
                if let SelectItem::Expr { expr, .. } = item {
                    crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
                        let call = self.is_writing_call(n);
                        if call {
                            *n = Expr::Literal(spg_sql::ast::Literal::Null);
                        }
                        call
                    });
                }
            }
            return Ok(());
        }
        let names: Vec<String> = (0..cols.len()).map(|i| alloc::format!("__c{i}")).collect();
        let outer: Vec<String> = cols
            .iter()
            .map(|(a, c)| alloc::format!("{a}.{c}"))
            .collect();
        let before = self.active_catalog().clone();
        let run = Rows {
            alias: "__j",
            names: &names,
            outer: &outer,
            calls: &calls,
            filter: None,
        };
        let table = match self.call_rows(&run, &rows) {
            Ok(t) => t,
            Err(e) => {
                self.put_catalog_back(before);
                return Err(e);
            }
        };
        let header: Vec<String> = names
            .iter()
            .cloned()
            .chain((0..calls.len()).map(|i| alloc::format!("__w{i}")))
            .collect();
        let sql = alloc::format!(
            "SELECT * FROM (VALUES {}) AS __j({})",
            table.join(", "),
            header.join(", ")
        );
        let spg_sql::ast::Statement::Select(values) =
            spg_sql::parser::parse_stored_statement(&sql).map_err(EngineError::Parse)?
        else {
            return Ok(());
        };
        q.from = values.from;
        *s = q;
        Ok(())
    }
}
