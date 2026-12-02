//! `ON CONFLICT DO UPDATE`: what its SET and WHERE make of an existing row
//! and the incoming one it turned away. The two are one row, the incoming
//! one's columns known as `excluded.c`, so an expression reads them by
//! their types wherever it stands, a subquery's included.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SrcToken};
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use super::returning::{Version, version_cells};
use super::{assigned_value, is_column_default_marker, merge_values};
use crate::eval::{DmlSession, EvalContext, EvalError};
use crate::select::{SYSTEM_COLUMN_TYPES, SYSTEM_COLUMNS};
use crate::system_catalog::relation_oid;
use crate::{CancelToken, Engine, EngineError};

/// The clause, its names and subqueries resolved once for the statement.
pub(super) struct ConflictUpdate {
    /// What the existing row is known as.
    name: String,
    /// The table's columns, then the incoming row's.
    columns: Vec<ColumnSchema>,
    set: Vec<(usize, Expr)>,
    filter: Option<Expr>,
    /// The table's oid, when a system column of the existing row is read.
    system: Option<i64>,
    sess: DmlSession,
}

impl ConflictUpdate {
    pub(super) fn new(
        engine: &Engine,
        (table, target): (&str, &str),
        set: &[(String, Expr)],
        filter: Option<&Expr>,
    ) -> Result<Self, EngineError> {
        let missing = || StorageError::TableNotFound { name: table.into() };
        let t = engine.active_catalog().get_by_key(table);
        let cols = &t.ok_or_else(missing)?.schema().columns;
        let at = |name: &String| {
            let found = cols.iter().position(|c| c.name == *name);
            found.ok_or_else(|| {
                EngineError::Eval(EvalError::ColumnNotFound {
                    token: SrcToken::NONE,
                    name: name.clone(),
                })
            })
        };
        let mysql = engine.sess().speaks_mysql;
        let resolved = |e: &Expr| {
            let mut e = e.clone();
            // MySQL names a column in any case, `VALUES(c)` among them
            if mysql {
                crate::expr_analysis::rewrite_nodes_mut(&mut e, &mut |n| {
                    if let Expr::Column(c) = n
                        && c.qualifier.as_deref() == Some("excluded")
                        && let Some(col) =
                            cols.iter().find(|k| k.name.eq_ignore_ascii_case(&c.name))
                    {
                        c.name.clone_from(&col.name);
                    }
                    false
                });
            }
            e
        };
        let mut columns: Vec<ColumnSchema> = (cols.iter().cloned())
            .chain(merge_values::named("excluded", cols))
            .collect();
        let reads = |e: &Expr| crate::select::expr_references_ctid(e);
        let system = (set.iter().map(|(_, e)| e).chain(filter).any(reads)).then(|| {
            let types = SYSTEM_COLUMNS.iter().zip(SYSTEM_COLUMN_TYPES);
            columns.extend(types.map(|(n, ty)| ColumnSchema::new(*n, ty, true)));
            relation_oid(engine.active_catalog(), table).unwrap_or(0)
        });
        Ok(Self {
            name: String::from(target),
            set: (set.iter())
                .map(|(name, e)| Ok((at(name)?, resolved(e))))
                .collect::<Result<_, EngineError>>()?,
            filter: filter.map(resolved),
            columns,
            system,
            sess: engine.dml_session(),
        })
    }

    /// The row `existing` becomes, or none when the WHERE does not hold. An
    /// empty SET is `REPLACE`'s: the incoming row itself.
    pub(super) fn apply(
        &self,
        engine: &Engine,
        (existing, version): (&[Value<'static>], Version),
        incoming: &[Value<'static>],
    ) -> Result<Option<Vec<Value<'static>>>, EngineError> {
        if self.set.is_empty() {
            return Ok(Some(incoming.to_vec()));
        }
        let mut ctx = EvalContext::new(&self.columns, Some(&self.name))
            .with_catalog(engine.active_catalog())
            .with_session(&self.sess);
        ctx.own_columns = Some(existing.len());
        let mut row = Row::new([existing, incoming].concat());
        if let Some(oid) = self.system {
            row.values.extend(version_cells(version, 0, oid));
        }
        let value = |e: &Expr| {
            if crate::expr_has_subquery(e) {
                return engine.eval_expr_with_correlated(e, &row, &ctx, CancelToken::none(), None);
            }
            Ok(crate::eval::eval_expr(e, &row, &ctx)?)
        };
        if let Some(w) = &self.filter
            && !crate::eval::predicate_is_true(&value(w)?, "WHERE", ctx.mysql_dialect)?
        {
            return Ok(None);
        }
        let mut new = existing.to_vec();
        for (at, e) in &self.set {
            let col = &self.columns[*at];
            new[*at] = if is_column_default_marker(e) {
                engine.assigned_default(col, &self.sess, None)?
            } else {
                assigned_value::of(value(e)?, e, (*at, col), &ctx)?
            };
        }
        Ok(Some(new))
    }
}
