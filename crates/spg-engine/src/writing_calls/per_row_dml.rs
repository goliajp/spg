//! An UPDATE or DELETE of one table whose SET or WHERE calls a function
//! that writes: PostgreSQL 18.6 runs the call for each row in turn, a
//! WHERE's for every row it scans and a SET's for each row it keeps. The
//! rows are read first, by position, each call then runs with the engine
//! writable, and the statement runs once per row on that row alone.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, ColumnName, Expr, Statement};
use spg_storage::{Row, Value};

use super::per_row::bind_row;
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// The parts of the statement a per-row run reads.
struct Target<'s> {
    table: &'s str,
    qualified: bool,
    alias: String,
    filter: Option<&'s Expr>,
    sets: Vec<&'s Expr>,
}

fn target(stmt: &Statement) -> Option<Target<'_>> {
    let alias = |a: &Option<String>, t: &str| {
        a.clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(t)))
    };
    match stmt {
        Statement::Update(u)
            if u.from_sources.is_none() && u.order_limit.is_none() && u.ctes.is_empty() =>
        {
            Some(Target {
                table: &u.table,
                qualified: u.table_qualified,
                alias: alias(&u.alias, &u.table),
                filter: u.where_.as_ref(),
                sets: u.assignments.iter().map(|(_, e)| e).collect(),
            })
        }
        Statement::Delete(d)
            if d.using.is_none() && d.order_limit.is_none() && d.ctes.is_empty() =>
        {
            Some(Target {
                table: &d.table,
                qualified: d.table_qualified,
                alias: alias(&d.alias, &d.table),
                filter: d.where_.as_ref(),
                sets: Vec::new(),
            })
        }
        _ => None,
    }
}

impl Engine {
    fn writes_in(&self, e: &Expr) -> bool {
        self.calls_writing(e)
    }

    /// `e` with each call in it to a function that writes run for this row.
    fn run_calls_for(
        &mut self,
        e: &mut Expr,
        row: (&str, &[String], &[Value<'static>]),
    ) -> Result<(), EngineError> {
        let mut calls: Vec<Expr> = Vec::new();
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            if !self.is_writing_call(n) {
                return false;
            }
            let at = alloc::format!("__w{}", calls.len());
            calls.push(core::mem::replace(n, Expr::Column(ColumnName::bare(at))));
            true
        });
        let mut values = Vec::with_capacity(calls.len());
        for mut call in calls {
            super::correlated::bind_subqueries(
                &mut call,
                row.0,
                row.1,
                row.2,
                self.active_catalog(),
            );
            bind_row(&mut call, row.0, row.1, row.2)?;
            crate::unread::outer_checked::run(|| self.resolve_writing_calls_in(&mut call, &[]))?;
            values.push(call);
        }
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            let at = match n {
                Expr::Column(c) if c.qualifier.is_none() => c
                    .name
                    .strip_prefix("__w")
                    .and_then(|i| i.parse::<usize>().ok()),
                _ => None,
            };
            if let Some(v) = at.and_then(|i| values.get(i)) {
                *n = v.clone();
            }
            at.is_some()
        });
        Ok(())
    }

    /// An UPDATE or DELETE whose SET or WHERE calls a function that writes,
    /// run row by row; `None` for any other statement.
    pub(crate) fn writing_dml_per_row(
        &mut self,
        stmt: &Statement,
    ) -> Result<Option<QueryResult>, EngineError> {
        let Some(t) = target(stmt) else {
            return Ok(None);
        };
        let calls = t.sets.iter().copied().chain(t.filter);
        if self.active_catalog().functions().is_empty() && !self.calls_large_objects(calls) {
            return Ok(None);
        }
        let in_filter = t.filter.is_some_and(|w| self.writes_in(w));
        if !in_filter && !t.sets.iter().any(|e| self.writes_in(e)) {
            return Ok(None);
        }
        let table = spg_sql::parser::parse_stored_statement(&alloc::format!(
            "SELECT ctid, * FROM t AS \"{}\"",
            t.alias.replace('"', "\"\"")
        ))
        .map_err(EngineError::Parse)?;
        let Statement::Select(mut source) = table else {
            return Ok(None);
        };
        // the rows are read from the relation the statement's name was bound
        // to, by that key itself rather than the key written back as text
        let Some(from) = source.from.as_mut() else {
            return Ok(None);
        };
        from.primary.name = String::from(t.table);
        from.primary.qualified = t.qualified;
        let (plain, writing) = match t.filter {
            Some(w) if in_filter => self.split_filter(w),
            other => (other.cloned(), None),
        };
        source.where_ = plain;
        let QueryResult::Rows { columns, rows } =
            self.exec_select_cancel(&source, CancelToken::none())?
        else {
            return Ok(None);
        };
        let names: Vec<String> = columns.iter().skip(1).map(|c| c.name.clone()).collect();
        // a failure is the statement's: its undo takes back the calls' writes
        let alias = t.alias.clone();
        self.dml_rows(stmt, (&alias, &names, writing.as_ref()), &rows)
            .map(Some)
    }

    fn dml_rows(
        &mut self,
        stmt: &Statement,
        (alias, names, filter): (&str, &[String], Option<&Expr>),
        rows: &[Row<'static>],
    ) -> Result<QueryResult, EngineError> {
        let mut affected = 0;
        let mut out: Option<(Vec<spg_storage::ColumnSchema>, Vec<Row<'static>>)> = None;
        for row in rows {
            // the first column is the row's position
            let (tid, values) = (&row.values[0], &row.values[1..]);
            if let Some(w) = filter {
                let mut e = w.clone();
                super::correlated::bind_subqueries(
                    &mut e,
                    alias,
                    names,
                    values,
                    self.active_catalog(),
                );
                bind_row(&mut e, alias, names, values)?;
                let kept = crate::unread::outer_checked::run(|| {
                    self.resolve_writing_calls_in(&mut e, &[])?;
                    self.value_of(e, &[])
                })?;
                if !matches!(kept, Value::Bool(true)) {
                    continue;
                }
            }
            let at_row = Expr::Binary {
                lhs: alloc::boxed::Box::new(Expr::Column(ColumnName::bare("ctid"))),
                op: BinOp::Eq,
                rhs: alloc::boxed::Box::new(super::value_expr(tid.clone())?),
            };
            let mut one = stmt.clone();
            match &mut one {
                Statement::Update(u) => {
                    for (_, e) in &mut u.assignments {
                        self.run_calls_for(e, (alias, names, values))?;
                    }
                    u.where_ = Some(at_row);
                }
                Statement::Delete(d) => d.where_ = Some(at_row),
                _ => {}
            }
            match self.execute_stmt_with_cancel(one, CancelToken::none())? {
                QueryResult::CommandOk { affected: n, .. } => affected += n,
                QueryResult::Rows { columns, rows } => {
                    affected += rows.len();
                    out.get_or_insert_with(|| (columns, Vec::new()))
                        .1
                        .extend(rows);
                }
            }
        }
        let returns = matches!(stmt, Statement::Update(u) if u.returning.is_some())
            || matches!(stmt, Statement::Delete(d) if d.returning.is_some());
        Ok(match out {
            Some((columns, rows)) => QueryResult::Rows { columns, rows },
            // no row: RETURNING still answers its columns
            None if returns => {
                let mut none = stmt.clone();
                let nothing = Some(Expr::Literal(spg_sql::ast::Literal::Bool(false)));
                match &mut none {
                    Statement::Update(u) => {
                        // no call runs, so none is left to send it back here
                        for (_, e) in &mut u.assignments {
                            crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
                                let call = self.is_writing_call(n);
                                if call {
                                    *n = Expr::Literal(spg_sql::ast::Literal::Null);
                                }
                                call
                            });
                        }
                        u.where_ = nothing;
                    }
                    Statement::Delete(d) => d.where_ = nothing,
                    _ => {}
                }
                self.execute_stmt_with_cancel(none, CancelToken::none())?
            }
            None => QueryResult::CommandOk {
                affected,
                modified_catalog: self.catalog_change_is_committed(),
            },
        })
    }
}
