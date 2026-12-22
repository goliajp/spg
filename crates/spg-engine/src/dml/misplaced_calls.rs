//! The calls a clause of INSERT, UPDATE, DELETE or MERGE may not make, in
//! PostgreSQL 18.6's words: an aggregate, a window function, and, but for
//! a single row of VALUES, a set-returning one.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{
    Expr, FromClause, InsertStatement, LimitExpr, MergeAction, MergeStatement, OnConflictAction,
    SelectItem, Statement, UpdateFromSources,
};

use spg_sql::element_position::Element;

use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

/// `e` as written: a source column the parser read through its correlated
/// subquery over `src` (one item, LIMIT 1, the statement's own WHERE) is the
/// column again; only a call that may return a set needs it so.
fn unlowered<'e>(engine: &Engine, e: &'e Expr, src: &UpdateFromSources) -> Cow<'e, Expr> {
    if !engine.may_call_set(e) {
        return Cow::Borrowed(e);
    }
    let mut e = e.clone();
    crate::expr_analysis::rewrite_nodes_mut(&mut e, &mut |n| {
        let Expr::ScalarSubquery(q) = &*n else {
            return false;
        };
        if let ([SelectItem::Expr { expr, .. }], Some(LimitExpr::Literal(1))) =
            (q.items.as_slice(), &q.limit)
            && q.from.as_ref() == Some(&src.from)
            && q.where_ == src.sub_where
        {
            let leaf = expr.clone();
            *n = leaf;
        }
        true
    });
    Cow::Owned(e)
}

impl Engine {
    /// Refuse `stmt` for such a call.
    pub(crate) fn refuse_misplaced_calls(&self, stmt: &Statement) -> Result<(), EngineError> {
        // a release before 9.2.0 left such a call, and the count of an
        // INSERT's values, to the row that reached it
        if crate::replay_mode::older_release() {
            return Ok(());
        }
        if self.sess().speaks_mysql {
            return self.refuse_mysql_arity(stmt);
        }
        // a relation that is not there is refused first
        let table = target(stmt).map(|(name, qualified)| {
            let found = self.active_catalog().get_written(name, qualified);
            (found, self.active_catalog().has_view(name))
        });
        if let Some((None, false)) = table {
            return Ok(());
        }
        // a call's overload is chosen by its arguments' types, the target's columns
        let target = match table {
            Some((Some(t), _)) => t.schema().columns.as_slice(),
            _ => &[],
        };
        // an `UPDATE … FROM` or `DELETE … USING` reads its sources too, which
        // the parser reads through correlated subqueries over them; PG's forms
        // keep their SET and RETURNING as written
        let (src, ctes) = match stmt {
            Statement::Update(s) => (s.from_sources.as_deref(), s.ctes.as_slice()),
            Statement::Delete(s) => (s.using.as_deref(), s.ctes.as_slice()),
            _ => (None, &[][..]),
        };
        let written = src.and_then(|f| f.written.as_deref());
        let as_written = |e| match src {
            Some(src) if written.is_none() => unlowered(self, e, src),
            _ => Cow::Borrowed(e),
        };
        let (assignments, returning) = match (stmt, written) {
            (_, Some(w)) => (w.assignments.as_slice(), &w.returning),
            (Statement::Update(s), None) => (s.assignments.as_slice(), &s.returning),
            (Statement::Delete(s), None) => (&[][..], &s.returning),
            _ => (&[][..], &None),
        };
        let returned = returning.iter().flatten().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let mut read = assignments.iter().map(|(_, e)| e).chain(returned);
        // the sources are described only for a call that may return a set
        let cols = match src {
            Some(src) if read.any(|e| self.may_call_set(e)) => {
                Cow::Owned(self.sources_scope(stmt, target, &src.from, ctes))
            }
            _ => Cow::Borrowed(target),
        };
        let sets = Some(&*cols);
        match stmt {
            Statement::Insert(s) => {
                self.refuse_arity(s)?;
                let many = s.rows.len() > 1;
                for e in s.rows.iter().flatten() {
                    self.refuse_calls(e, "VALUES", sets.filter(|_| many))?;
                }
                if let Some(oc) = &s.on_conflict
                    && let OnConflictAction::Update {
                        assignments,
                        where_,
                    } = &oc.action
                {
                    for (_, e) in assignments {
                        self.refuse_calls(e, "UPDATE", sets)?;
                    }
                    if let Some(w) = where_ {
                        self.refuse_calls(w, "WHERE", sets)?;
                    }
                }
            }
            Statement::Update(_) | Statement::Delete(_) => {
                for (_, e) in assignments {
                    self.refuse_calls(&as_written(e), "UPDATE", sets)?;
                }
            }
            Statement::Merge(s) => self.refuse_merge_calls(s, sets)?,
            _ => return Ok(()),
        }
        let returning = match stmt {
            Statement::Insert(s) => &s.returning,
            Statement::Merge(s) => &s.returning,
            _ => returning,
        };
        for it in returning.iter().flatten() {
            if let SelectItem::Expr { expr, .. } = it {
                self.refuse_calls(&as_written(expr), "RETURNING", sets)?;
            }
        }
        Ok(())
    }

    /// The columns the target and the sources of an `UPDATE … FROM` or a
    /// `DELETE … USING` have, a derived table's and a CTE's too, then each
    /// as `q.c`.
    fn sources_scope(
        &self,
        stmt: &Statement,
        target: &[ColumnSchema],
        from: &FromClause,
        ctes: &[spg_sql::ast::Cte],
    ) -> Vec<ColumnSchema> {
        let cat = self.active_catalog();
        let ctes: Vec<&spg_sql::ast::Cte> = ctes.iter().collect();
        let (name, alias) = match stmt {
            Statement::Update(s) => (s.table.as_str(), s.alias.as_deref()),
            Statement::Delete(s) => (s.table.as_str(), s.alias.as_deref()),
            _ => return target.to_vec(),
        };
        let q = alias.unwrap_or(spg_sql::namespace::bare_of(name));
        let mut items = alloc::vec![(q, target.to_vec())];
        // a LATERAL source reads the sources before it
        let mut before = Vec::new();
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            let cols = crate::select::srf_clauses::typed_columns(t, cat, &ctes, &before);
            before.extend(crate::select::srf_clauses::qualified(t, &cols));
            let q = (t.alias.as_deref()).unwrap_or(spg_sql::namespace::bare_of(&t.name));
            items.push((q, cols));
        }
        let mut copies = Vec::new();
        for (q, cols) in &items {
            copies.extend(cols.iter().map(|c| ColumnSchema {
                name: alloc::format!("{q}.{}", c.name),
                ..c.clone()
            }));
        }
        let mut all: Vec<ColumnSchema> = items.into_iter().flat_map(|(_, c)| c).collect();
        all.extend(copies);
        all
    }

    fn refuse_merge_calls(
        &self,
        s: &MergeStatement,
        sets: Option<&[ColumnSchema]>,
    ) -> Result<(), EngineError> {
        self.refuse_calls(&s.on, "JOIN conditions", sets)?;
        for cl in &s.clauses {
            if let Some(c) = &cl.condition {
                self.refuse_calls(c, "MERGE WHEN conditions", sets)?;
            }
            match &cl.action {
                MergeAction::Update { assignments } => {
                    for (_, e) in assignments {
                        self.refuse_calls(e, "UPDATE", sets)?;
                    }
                }
                MergeAction::Insert { values, .. } => {
                    for e in values {
                        self.refuse_calls(e, "VALUES", sets)?;
                    }
                }
                MergeAction::Delete | MergeAction::DoNothing => {}
            }
        }
        Ok(())
    }

    pub(crate) fn refuse_calls(
        &self,
        e: &Expr,
        clause: &str,
        sets: Option<&[ColumnSchema]>,
    ) -> Result<(), EngineError> {
        let mut refused = None;
        crate::expr_analysis::rewrite_nodes_mut(&mut e.clone(), &mut |n| {
            refused = match n {
                _ if refused.is_some() => return true,
                Expr::WindowFunction { .. } => Some("window"),
                n if crate::aggregate::outer_aggregates::is_aggregate_call(n) => Some("aggregate"),
                n if sets.is_some_and(|c| self.refused_set_call(n, c)) => Some("set-returning"),
                _ => None,
            };
            refused.is_some()
        });
        match refused {
            Some(kind) => Err(EngineError::Unsupported(alloc::format!(
                "{kind} functions are not allowed in {clause}"
            ))),
            None => Ok(()),
        }
    }

    /// As many expressions as columns to take them.
    fn refuse_arity(&self, s: &InsertStatement) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let want = match &s.columns {
            Some(c) => c.len(),
            None => match cat.get_written(&s.table, s.table_qualified) {
                Some(t) => t.schema().columns.len(),
                None => cat
                    .view_written(&s.table, s.table_qualified)
                    .map_or(0, |view| self.view_column_names(&view.name).len()),
            },
        };
        let width = s.rows.first().map_or(0, alloc::vec::Vec::len);
        for (row, r) in s.rows.iter().enumerate().skip(1) {
            if r.len() != width {
                let at = Element::Value { row, col: 0 };
                return Err(arity(at, "VALUES lists must all be the same length"));
            }
        }
        let items = s.select_source.as_ref().map(|q| &q.items);
        let listed = items
            .filter(|i| !i.is_empty() && i.iter().all(|i| matches!(i, SelectItem::Expr { .. })));
        let got = match listed {
            Some(i) => i.len(),
            None if s.rows.is_empty() => return Ok(()),
            None => width,
        };
        if got > want {
            let at = match listed {
                Some(_) => Element::Item(want),
                None => Element::Value { row: 0, col: want },
            };
            return Err(arity(at, "INSERT has more expressions than target columns"));
        }
        match &s.columns {
            // past INSERT INTO and the table's name
            Some(c) if got < want => {
                let at = Element::Word {
                    from: 3,
                    word: c[got].clone(),
                    nth: 0,
                };
                let msg = "INSERT has more target columns than expressions";
                Err(arity(at, msg))
            }
            _ => Ok(()),
        }
    }

    /// A row of VALUES that calls a set-returning function is as many rows
    /// as it returns: the SELECT of it.
    pub(super) fn values_of_sets(&self, stmt: &mut InsertStatement) {
        let [row] = stmt.rows.as_slice() else {
            return;
        };
        if !row.iter().any(|e| self.expr_contains_srf(e)) {
            return;
        }
        let items = stmt.rows.remove(0).into_iter();
        stmt.select_source = Some(alloc::boxed::Box::new(spg_sql::ast::SelectStatement {
            items: items
                .map(|expr| SelectItem::Expr { expr, alias: None })
                .collect(),
            ..spg_sql::ast::SelectStatement::default()
        }));
    }
}

fn target(stmt: &Statement) -> Option<(&str, bool)> {
    Some(match stmt {
        Statement::Insert(s) => (s.table.as_str(), s.table_qualified),
        Statement::Update(s) => (s.table.as_str(), s.table_qualified),
        Statement::Delete(s) => (s.table.as_str(), s.table_qualified),
        Statement::Merge(s) => (s.target.as_str(), true),
        _ => return None,
    })
}

impl Engine {
    /// Does RETURNING read the database, through a query or a function of
    /// its own? It reads as of the statement's start.
    pub(crate) fn returning_reads(&self, returning: Option<&alloc::vec::Vec<SelectItem>>) -> bool {
        let cat = self.active_catalog();
        let reads = |e: &Expr| {
            let mut found = crate::subquery::expr_has_subquery(e);
            crate::describe::walk_expr(e, &mut |n| {
                if let Expr::FunctionCall { name, .. } = n {
                    found |= !cat.functions_on_path(name).is_empty();
                }
            });
            found
        };
        returning
            .into_iter()
            .flatten()
            .any(|i| matches!(i, SelectItem::Expr { expr, .. } if reads(expr)))
    }
}

/// The refusal of an INSERT at what PostgreSQL points at.
fn arity(at: Element, msg: &str) -> EngineError {
    EngineError::Located {
        at,
        inner: alloc::boxed::Box::new(EngineError::Unsupported(msg.into())),
    }
}
