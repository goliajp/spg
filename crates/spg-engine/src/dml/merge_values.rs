//! The values a MERGE's clauses read of one row, its target's columns and
//! then its source's: a condition that fails to evaluate fails the MERGE,
//! a subquery may read the row, and a value fits its column as an
//! UPDATE's does.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, MergeAction, MergeStatement, MergeWhenClause};
use spg_storage::{ColumnSchema, DataType, Row, StorageError, Value};

use super::is_column_default_marker;
use crate::eval::{EvalContext, EvalError};
use crate::{CancelToken, Engine, EngineError};

pub(super) struct MergeRows<'a> {
    pub(super) engine: &'a Engine,
    pub(super) cols: &'a [ColumnSchema],
    pub(super) sess: &'a crate::eval::DmlSession,
    pub(super) cancel: CancelToken<'a>,
}

pub(super) struct MergeSource {
    pub(super) columns: Vec<ColumnSchema>,
    pub(super) rows: Vec<Row<'static>>,
    pub(super) member_rows: Vec<usize>,
    pub(super) member_names: Vec<String>,
}

/// `cols` as the clauses name them: `alias.column`.
pub(super) fn named<'a>(
    alias: &'a str,
    cols: &'a [ColumnSchema],
) -> impl Iterator<Item = ColumnSchema> + 'a {
    cols.iter().map(move |c| ColumnSchema {
        name: alloc::format!("{alias}.{}", c.name),
        ..c.clone()
    })
}

/// Refuse, before any row is read, a name that may not be read where it is,
/// a condition whose type is known without
/// a row and is no boolean, and an INSERT of more values than the target's
/// `width` columns.
pub(super) fn check_conditions(
    stmt: &MergeStatement,
    ctx: &EvalContext<'_>,
    width: usize,
) -> Result<(), EngineError> {
    // a release before 9.2.0 left all of it to the row that reached it
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let actions = stmt.clauses.iter().flat_map(|c| match &c.action {
        MergeAction::Insert { values, .. } => values.iter().collect(),
        MergeAction::Update { assignments } => assignments.iter().map(|(_, e)| e).collect(),
        _ => Vec::new(),
    });
    let when = stmt.clauses.iter().filter_map(|c| c.condition.as_ref());
    let exprs: Vec<&Expr> = core::iter::once(&stmt.on)
        .chain(when)
        .chain(actions)
        .collect();
    if let Some(c) = crate::implicit_alias::first_refused_in(&exprs) {
        return Err(crate::implicit_alias::refusal(c, false));
    }
    let inserts = stmt.clauses.iter().filter_map(|c| match &c.action {
        MergeAction::Insert {
            columns, values, ..
        } => Some(columns.is_empty() && values.len() > width),
        _ => None,
    });
    if let Some(n) = inserts.into_iter().position(|over| over) {
        let inner = EngineError::Unsupported(String::from(
            "INSERT has more expressions than target columns",
        ));
        // the n-th INSERT of the statement, when no CTE may write one before it
        let insert = spg_sql::element_position::Element::Word {
            from: 0,
            word: String::from("insert"),
            nth: n,
        };
        let of = Some(alloc::boxed::Box::new(insert));
        if !stmt.ctes.is_empty() {
            return Err(inner);
        }
        let at = spg_sql::element_position::Element::Field { of, k: width };
        return Err(EngineError::Located {
            at,
            inner: inner.into(),
        });
    }
    let when = (stmt.clauses.iter()).filter_map(|c| Some(("WHEN", c.condition.as_ref()?)));
    for (clause, e) in core::iter::once(("JOIN/ON", &stmt.on)).chain(when) {
        let Expr::Column(c) = e else { continue };
        match crate::describe::describe_expr_type(e, ctx.columns) {
            None | Some(DataType::Bool) => {}
            Some(ty) => {
                return Err(EngineError::Eval(EvalError::NotBoolean {
                    clause,
                    type_name: crate::conversions::pg_type_name_for_error(ty),
                    token: c.token,
                }));
            }
        }
    }
    Ok(())
}

impl MergeRows<'_> {
    pub(super) fn value(
        &self,
        e: &Expr,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EngineError> {
        // a release before 9.2.0 ran no subquery here: a row that reached
        // one was refused
        if crate::expr_has_subquery(e) && !crate::replay_mode::older_release() {
            return (self.engine).eval_expr_with_correlated(e, row, ctx, self.cancel, None);
        }
        Ok(crate::eval::eval_expr(e, row, ctx)?)
    }

    /// The first of `clauses` whose condition holds of `row`.
    pub(super) fn first<'c>(
        &self,
        clauses: impl Iterator<Item = &'c MergeWhenClause>,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Option<&'c MergeWhenClause>, EngineError> {
        for c in clauses {
            let holds = match &c.condition {
                None => true,
                // a release before 9.2.0 took a condition that failed as false
                Some(e) if crate::replay_mode::older_release() => {
                    matches!(self.value(e, row, ctx), Ok(Value::Bool(true)))
                }
                Some(e) => {
                    let v = self.value(e, row, ctx)?;
                    crate::eval::predicate_is_true(&v, "WHEN", ctx.mysql_dialect)?
                }
            };
            if holds {
                return Ok(Some(c));
            }
        }
        Ok(None)
    }

    fn at(&self, name: &str) -> Result<usize, EngineError> {
        let found = self.cols.iter().position(|c| c.name == name);
        found.ok_or_else(|| {
            EngineError::Eval(EvalError::ColumnNotFound {
                token: spg_sql::ast::SrcToken::NONE,
                name: String::from(name),
            })
        })
    }

    fn fitted(
        &self,
        e: &Expr,
        at: usize,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EngineError> {
        let v = self.value(e, row, ctx)?;
        super::assigned_value::of(v, e, (at, &self.cols[at]), ctx)
    }

    /// `old`, the target's values in `row`, as `SET` leaves them.
    pub(super) fn updated(
        &self,
        set: &[(String, Expr)],
        old: &[Value<'static>],
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Vec<Value<'static>>, EngineError> {
        let mut new = old.to_vec();
        for (name, e) in set {
            let at = self.at(name)?;
            new[at] = if is_column_default_marker(e) {
                self.engine
                    .assigned_default(&self.cols[at], self.sess, None)?
            } else {
                self.fitted(e, at, row, ctx)?
            };
        }
        Ok(new)
    }

    /// The row `INSERT` makes of `row`, and which of its columns it gives:
    /// those left out and `DEFAULT` are the INSERT's to fill.
    pub(super) fn inserted(
        &self,
        columns: &[String],
        values: &[Expr],
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<(Vec<usize>, Vec<Value<'static>>), EngineError> {
        let mut given = Vec::new();
        let mut new = alloc::vec![Value::Null; self.cols.len()];
        for (i, e) in values.iter().enumerate() {
            let at = match columns.get(i) {
                Some(name) => self.at(name)?,
                None => i,
            };
            if !is_column_default_marker(e) {
                // the INSERT reads a composite's value itself
                new[at] = if self.cols[at].user_composite_type.is_some() {
                    self.value(e, row, ctx)?
                } else {
                    self.fitted(e, at, row, ctx)?
                };
                given.push(at);
            }
        }
        Ok((given, new))
    }
}

impl Engine {
    pub(super) fn read_merge_source(
        &self,
        name: &str,
        cancel: CancelToken<'_>,
        profile: super::merge_stats::MergeProfile,
    ) -> Result<MergeSource, EngineError> {
        let catalog = self.active_catalog();
        let table = catalog
            .get(name)
            .ok_or_else(|| StorageError::TableNotFound {
                name: String::from(name),
            })?;
        let columns = &table.schema().columns;
        let key = &table.schema().name;
        let policy = self.rls_select_using_predicate(key, table.schema())?;
        let snap = self.current_snapshot();
        let pull = |t: &spg_storage::Table| {
            let mut rows: Vec<_> = t.scan_visible(&snap).map(|(_, row)| row.clone()).collect();
            rows.extend(crate::constraints::iter_cold_rows_of_parent(catalog, t));
            rows
        };
        let partitions = crate::partition_prune::kept_leaves(catalog, key, None);
        let reads_parent = partitions.is_none();
        let (mut rows, children) = match partitions {
            Some(leaves) => (Vec::new(), leaves),
            None => (
                pull(table),
                crate::partition::inheritance_descendants(catalog, key),
            ),
        };
        let mut member_rows = Vec::new();
        let mut member_names = Vec::new();
        let reports_names = matches!(profile, super::merge_stats::MergeProfile::Stages);
        let report_members = policy.is_none() && children.len() + usize::from(reads_parent) > 1;
        if report_members && reads_parent {
            member_rows.push(rows.len());
            if reports_names {
                member_names.push(String::from(spg_sql::namespace::bare_of(key)));
            }
        }
        let positions: Vec<_> = (0..columns.len()).collect();
        for name in children {
            cancel.check()?;
            let child = catalog
                .get_by_key(&name)
                .ok_or(StorageError::TableNotFound { name })?;
            let mapping = crate::partition::attach_columns::in_child(
                columns,
                &child.schema().columns,
                &positions,
            );
            let child_rows = pull(child);
            if report_members {
                member_rows.push(child_rows.len());
                if reports_names {
                    member_names.push(String::from(spg_sql::namespace::bare_of(
                        &child.schema().name,
                    )));
                }
            }
            if mapping == positions && child.schema().columns.len() == columns.len() {
                rows.extend(child_rows);
            } else {
                rows.extend(
                    child_rows.into_iter().map(|row| {
                        Row::new(mapping.iter().map(|&p| row.values[p].clone()).collect())
                    }),
                );
            }
        }
        if let Some(policy) = policy {
            // inherited rows are checked against the named parent's columns and policy
            let alias = spg_sql::namespace::bare_of(key);
            rows = self.filter_merge_source_rows(&policy, (columns, alias), rows, cancel)?;
        }
        Ok(MergeSource {
            columns: columns.clone(),
            rows,
            member_rows,
            member_names,
        })
    }

    fn filter_merge_source_rows(
        &self,
        policy: &Expr,
        source: (&[ColumnSchema], &str),
        rows: Vec<Row<'static>>,
        cancel: CancelToken<'_>,
    ) -> Result<Vec<Row<'static>>, EngineError> {
        let (columns, alias) = source;
        let ctx = self.ev_ctx(columns, Some(alias));
        let mut visible = Vec::with_capacity(rows.len());
        for row in rows {
            cancel.check()?;
            let value = self.eval_expr_with_correlated(policy, &row, &ctx, cancel, None)?;
            if crate::eval::predicate_is_true(&value, "WHERE", false)? {
                visible.push(row);
            }
        }
        Ok(visible)
    }

    /// `stmt` with each subquery that reads none of its rows as its answer.
    pub(super) fn merge_subqueries(
        &self,
        stmt: &MergeStatement,
        cancel: CancelToken<'_>,
    ) -> Result<MergeStatement, EngineError> {
        let mut out = stmt.clone();
        if crate::replay_mode::older_release() {
            return Ok(out);
        }
        self.resolve_expr_subqueries(&mut out.on, cancel)?;
        for c in &mut out.clauses {
            let of_action = match &mut c.action {
                MergeAction::Update { assignments } => {
                    assignments.iter_mut().map(|(_, e)| e).collect()
                }
                MergeAction::Insert { values, .. } => values.iter_mut().collect(),
                MergeAction::Delete | MergeAction::DoNothing => Vec::new(),
            };
            for e in c.condition.iter_mut().chain(of_action) {
                self.resolve_expr_subqueries(e, cancel)?;
            }
        }
        Ok(out)
    }
}
