//! A SELECT over one FROM item whose output calls a function that writes:
//! PostgreSQL 18.6 runs the call once for each row, in turn, and each call
//! sees what the ones before it wrote. The rows are read first, each call
//! then runs with the engine writable, and the query reads the calls'
//! values from a VALUES table of those rows.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Cte, Expr, SelectItem, SelectStatement};
use spg_storage::Value;

use crate::{CancelToken, Engine, EngineError, QueryResult};

/// How many rows a LIMIT reads, the OFFSET ones it passes over included:
/// PostgreSQL evaluates an output the sort does not need on each of them,
/// after the sort.
pub(super) fn rows_read(s: &SelectStatement) -> Option<spg_sql::ast::LimitExpr> {
    use spg_sql::ast::LimitExpr::Literal;
    match (&s.limit, &s.offset) {
        (Some(Literal(l)), None) => Some(Literal(*l)),
        (Some(Literal(l)), Some(Literal(o))) => Some(Literal(l.saturating_add(*o))),
        _ => None,
    }
}

fn quoted(name: &str) -> String {
    alloc::format!("\"{}\"", name.replace('"', "\"\""))
}

/// `e` with each column of the row (`alias`, `names`) read as its value.
pub(super) fn bind_row(
    e: &mut Expr,
    alias: &str,
    names: &[String],
    values: &[Value<'static>],
) -> Result<(), EngineError> {
    let mut failed = None;
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        let Expr::Column(c) = n else {
            return false;
        };
        let mine = c
            .qualifier
            .as_deref()
            .is_none_or(|q| q.eq_ignore_ascii_case(alias));
        let at = names.iter().position(|m| m.eq_ignore_ascii_case(&c.name));
        if let (true, Some(i)) = (mine, at) {
            match super::value_expr(values[i].clone()) {
                Ok(v) => *n = v,
                Err(e) => failed = Some(e),
            }
            return true;
        }
        false
    });
    failed.map_or(Ok(()), Err)
}

impl Engine {
    /// Whether `n` calls a function whose body writes, or is a subquery
    /// that does.
    pub(super) fn is_writing_call(&self, n: &Expr) -> bool {
        let Expr::FunctionCall { name, .. } = n else {
            return self.is_writing_subquery(n);
        };
        let cat = self.active_catalog();
        self.is_large_object_call(n)
            || (cat.functions_on_path(name).iter()).any(|f| {
                super::writes_in(cat, f) || super::sql_bodies::as_plpgsql_setof(f).is_some()
            })
    }

    /// `s`, a SELECT over one FROM item, with each call in its output to a
    /// function that writes run row by row and read from a VALUES table.
    pub(crate) fn resolve_writing_calls_per_row(
        &mut self,
        s: &mut SelectStatement,
    ) -> Result<(), EngineError> {
        let Some(from) = &s.from else {
            return Ok(());
        };
        if !s.unions.is_empty() || !s.ctes.is_empty() {
            return Ok(());
        }
        if !from.joins.is_empty() {
            return self.resolve_writing_calls_joined(s);
        }
        let mut calls: Vec<Expr> = Vec::new();
        for item in &mut s.items {
            let SelectItem::Expr { expr, alias } = item else {
                continue;
            };
            let named = spg_sql::ast::figure_column_name(expr);
            let before = calls.len();
            crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
                if !self.is_writing_call(n) {
                    return false;
                }
                let column = alloc::format!("__w{}", calls.len());
                calls.push(core::mem::replace(
                    n,
                    Expr::Column(ColumnName::bare(column)),
                ));
                true
            });
            if calls.len() > before && alias.is_none() {
                *alias = named;
            }
        }
        // an ORDER BY naming an output position reads that output's value
        for o in &mut s.order_by {
            crate::expr_analysis::rewrite_nodes_mut(&mut o.expr, &mut |n| {
                let Some(i) = calls.iter().position(|c| c == n) else {
                    return false;
                };
                *n = Expr::Column(ColumnName::bare(alloc::format!("__w{i}")));
                true
            });
        }
        let alias = from
            .primary
            .alias
            .clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&from.primary.name)));
        // the rows the scan yields, filtered; a filter that itself writes is
        // run row by row, before the row's other calls. A LIMIT stops the
        // calls after the sort, unless the sort or a fold needs them
        let writes_filter = s.where_.as_ref().is_some_and(|w| self.calls_writing(w));
        if calls.is_empty() && !writes_filter {
            return Ok(());
        }
        let filter = match s.where_.take() {
            Some(w) if writes_filter => {
                let (plain, writing) = self.split_filter(&w);
                s.where_ = plain;
                writing
            }
            other => {
                s.where_ = other;
                None
            }
        };
        let mut source = SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: s.from.clone(),
            where_: s.where_.take(),
            ..SelectStatement::default()
        };
        let folds = s.items.iter().any(|i| match i {
            SelectItem::Expr { expr, .. } => crate::aggregate::contains_aggregate(expr),
            _ => false,
        });
        let sorts_by_call = s.order_by.iter().any(|o| {
            let mut found = false;
            let mut probe = o.expr.clone();
            crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
                found |= matches!(n, Expr::Column(c) if c.name.starts_with("__w"));
                found
            });
            found
        });
        if filter.is_none()
            && !sorts_by_call
            && !super::correlated::run_before_sort(s, &calls)
            && s.group_by.is_none()
            && s.having.is_none()
            && !s.distinct
            && !folds
        {
            source.order_by = s.order_by.clone();
            source.limit = rows_read(s);
        }
        let QueryResult::Rows { columns, rows } =
            self.exec_select_cancel(&source, CancelToken::none())?
        else {
            return Ok(());
        };
        let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        // a statement that fails leaves nothing behind, the calls' writes too
        let before = self.active_catalog().clone();
        let run = Rows {
            alias: &alias,
            names: &names,
            outer: &names,
            calls: &calls,
            filter: filter.as_ref(),
        };
        let table = match self.call_rows(&run, &rows) {
            Ok(t) => t,
            Err(e) => {
                self.put_catalog_back(before);
                return Err(e);
            }
        };
        if table.is_empty() {
            // no row, so no call: each reads NULL over an empty scan
            s.where_ = Some(Expr::Literal(spg_sql::ast::Literal::Bool(false)));
            for item in &mut s.items {
                if let SelectItem::Expr { expr, .. } = item {
                    crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
                        let call = matches!(n, Expr::Column(c) if c.name.starts_with("__w"));
                        if call {
                            *n = Expr::Literal(spg_sql::ast::Literal::Null);
                        }
                        call
                    });
                }
            }
            return Ok(());
        }
        let cols: Vec<String> = names
            .iter()
            .cloned()
            .chain((0..calls.len()).map(|i| alloc::format!("__w{i}")))
            .map(|n| quoted(&n))
            .collect();
        let sql = alloc::format!(
            "SELECT * FROM (VALUES {}) AS {}({})",
            table.join(", "),
            quoted(&alias),
            cols.join(", ")
        );
        let spg_sql::ast::Statement::Select(values) =
            spg_sql::parser::parse_stored_statement(&sql).map_err(EngineError::Parse)?
        else {
            return Ok(());
        };
        s.from = values.from;
        Ok(())
    }

    /// Each row as a VALUES tuple, its calls run in turn: the filter's
    /// first, and the rest only for a row the filter keeps.
    pub(super) fn call_rows(
        &mut self,
        run: &Rows<'_>,
        rows: &[spg_storage::Row<'static>],
    ) -> Result<Vec<String>, EngineError> {
        let mut table: Vec<String> = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(w) = run.filter {
                let mut e = w.clone();
                self.bind_whole_row(&mut e, run, &row.values)?;
                self.resolve_writing_calls_in(&mut e, &[])?;
                if !matches!(self.value_of(e, &[])?, Value::Bool(true)) {
                    continue;
                }
            }
            let mut cells: Vec<String> = Vec::with_capacity(run.names.len() + run.calls.len());
            for v in &row.values {
                cells.push(alloc::format!("{}", super::value_expr(v.clone())?));
            }
            for call in run.calls {
                let mut e = call.clone();
                self.bind_whole_row(&mut e, run, &row.values)?;
                self.resolve_writing_calls_in(&mut e, &[])?;
                cells.push(alloc::format!("{e}"));
            }
            table.push(alloc::format!("({})", cells.join(", ")));
        }
        Ok(table)
    }

    /// The value of `e`, which reads no column (but may read `ctes`).
    pub(super) fn value_of(&self, e: Expr, ctes: &[Cte]) -> Result<Value<'static>, EngineError> {
        let probe = SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: e,
                alias: None
            }],
            ctes: ctes.to_vec(),
            ..SelectStatement::default()
        };
        match self.exec_select_cancel(&probe, CancelToken::none())? {
            QueryResult::Rows { rows, .. } => Ok(rows
                .into_iter()
                .next()
                .and_then(|r| r.values.into_iter().next())
                .unwrap_or(Value::Null)),
            QueryResult::CommandOk { .. } => Ok(Value::Null),
        }
    }
}

/// What each row of a per-row run is read and called with.
pub(super) struct Rows<'a> {
    pub(super) alias: &'a str,
    pub(super) names: &'a [String],
    /// The names a subquery reads the row's columns by, `names` but over
    /// a join, where they are `alias.column`.
    pub(super) outer: &'a [String],
    pub(super) calls: &'a [Expr],
    pub(super) filter: Option<&'a Expr>,
}
