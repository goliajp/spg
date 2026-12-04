//! `INSERT … SELECT` computes a row's defaults right after that row of the
//! source, as PostgreSQL 18.6 does: the source is a subquery the insert
//! pulls one row at a time, and the defaults are evaluated over each row
//! it hands up. With `x DEFAULT nextval('s')`, `INSERT INTO t (y) SELECT
//! nextval('s') FROM generate_series(1,3)` stores (2,1), (4,3), (6,5).
//!
//! The source here is run to the end before any row is inserted, so the
//! order only shows when both sides call something volatile. Then the
//! defaults that do are added to the source's own select list, after its
//! items, which evaluates them per source row in the same order. A source
//! that gathers its rows before projecting them (an aggregate, DISTINCT,
//! a window, ORDER BY, OFFSET, a set operation, a set-returning item) is
//! left alone: there PostgreSQL also reads every source row first.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, IdentityKind, InsertStatement, Literal, Overriding};
use spg_sql::ast::{SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use crate::{Engine, EngineError};

impl Engine {
    /// Move the volatile defaults of `stmt`'s left-out columns into its
    /// select list when its source is volatile too.
    pub(crate) fn draw_defaults_with_source(
        &self,
        stmt: &mut InsertStatement,
    ) -> Result<(), EngineError> {
        if self.sess().speaks_mysql || stmt.overriding == Overriding::User {
            return Ok(());
        }
        let Some(sel) = stmt.select_source.as_deref() else {
            return Ok(());
        };
        let srf = |i: &SelectItem| matches!(i, SelectItem::Expr { expr, .. } if self.expr_contains_srf(expr));
        if !streams_rows(sel) || sel.items.iter().any(srf) {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(table) = cat.get_written(&stmt.table, stmt.table_qualified) else {
            return Ok(());
        };
        let schema = table.schema();
        let supplied: Vec<String> = match &stmt.columns {
            Some(cols) => cols.clone(),
            None if sel
                .items
                .iter()
                .all(|i| matches!(i, SelectItem::Expr { .. })) =>
            {
                (schema.columns.iter())
                    .take(sel.items.len())
                    .map(|c| c.name.clone())
                    .collect()
            }
            None => return Ok(()),
        };
        let listed = |c: &ColumnSchema| supplied.iter().any(|s| *s == c.name);
        // an ALWAYS column the statement names is refused further on
        let always = |c: &ColumnSchema| c.identity == Some(IdentityKind::Always);
        if stmt.overriding == Overriding::None
            && schema.columns.iter().any(|c| listed(c) && always(c))
        {
            return Ok(());
        }
        let drawn: Vec<(&ColumnSchema, Expr)> = (schema.columns.iter())
            .filter(|c| !listed(c))
            .filter_map(|c| Some((c, self.volatile_default(cat, &schema.name, c)?)))
            .collect();
        if drawn.is_empty() || !self.select_calls_volatile(sel) {
            return Ok(());
        }
        if drawn.iter().any(|(c, _)| always(c)) {
            stmt.overriding = Overriding::System;
        }
        let mut columns = supplied;
        let mut items = Vec::with_capacity(drawn.len());
        for (col, expr) in drawn {
            columns.push(col.name.clone());
            items.push(SelectItem::Expr { expr, alias: None });
        }
        stmt.columns = Some(columns);
        if let Some(sel) = stmt.select_source.as_deref_mut() {
            sel.items.extend(items);
        }
        Ok(())
    }

    /// The default of `col` as an expression the select list can carry,
    /// when it calls something volatile.
    fn volatile_default(&self, cat: &Catalog, table: &str, col: &ColumnSchema) -> Option<Expr> {
        if col.generated_stored_expr.is_some() {
            return None;
        }
        if col.auto_increment {
            // a restart floor is applied by the counter, not by the sequence
            if col.auto_restart.is_some() {
                return None;
            }
            let key = crate::auto_counter::column_counter_sequence(cat, table, col);
            // held: the statement draws from it elsewhere, so the order shows
            return crate::stmt_sequences::holds(&key).then(|| Expr::FunctionCall {
                syntax: CallSyntax::Written,
                name: String::from(crate::stmt_sequences::NEXTVAL_DRAW),
                args: alloc::vec![Expr::Literal(Literal::String(key))],
            });
        }
        let mut e = spg_sql::parser::parse_expression(col.runtime_default.as_deref()?).ok()?;
        if !self.expr_calls_volatile(&e) {
            return None;
        }
        crate::stmt_sequences::rewrite_to_draws(&mut e);
        // a sequence call the statement holds no copy for cannot be drawn here
        (!calls_sequence(&e)).then_some(e)
    }

    fn select_calls_volatile(&self, sel: &SelectStatement) -> bool {
        let mut sel = sel.clone();
        let mut found = false;
        let _ = crate::substitute::walk_select_exprs_mut(&mut sel, &mut |e| {
            found |= self.expr_calls_volatile(e);
            Ok(())
        });
        found
    }

    /// Whether `e`, its subqueries included, calls a volatile function.
    fn expr_calls_volatile(&self, e: &Expr) -> bool {
        let cat = self.active_catalog();
        let found = core::cell::Cell::new(false);
        let _ = e.clone().for_each_node_mut::<EngineError>(
            &mut |n| {
                if let Expr::FunctionCall { name, .. } = n {
                    let volatile = is_draw(name) || {
                        let made = cat.functions_on_path(name);
                        if made.is_empty() {
                            crate::system_catalog::proc_attrs::is_volatile_builtin(name)
                        } else {
                            made.iter()
                                .any(|f| f.volatility == spg_storage::FN_VOLATILE)
                        }
                    };
                    found.set(found.get() | volatile);
                }
                Ok(())
            },
            &mut |sub| {
                found.set(found.get() | self.select_calls_volatile(sub));
                Ok(())
            },
        );
        found.get()
    }
}

fn is_draw(name: &str) -> bool {
    use crate::stmt_sequences::{CURRVAL_DRAW, LASTVAL_DRAW, NEXTVAL_DRAW, SETVAL_DRAW};
    [NEXTVAL_DRAW, CURRVAL_DRAW, LASTVAL_DRAW, SETVAL_DRAW].contains(&name)
}

fn calls_sequence(e: &Expr) -> bool {
    let mut found = false;
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::FunctionCall { name, .. } = n {
                let bare = spg_sql::namespace::bare_of(name);
                found |= ["nextval", "currval", "setval", "lastval"]
                    .iter()
                    .any(|f| bare.eq_ignore_ascii_case(f));
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

/// Whether `sel` projects each row as it is read, which is when PostgreSQL
/// hands it to the insert before reading the next.
fn streams_rows(sel: &SelectStatement) -> bool {
    let windowed = sel.items.iter().any(|i| match i {
        SelectItem::Expr { expr, .. } => {
            let mut found = false;
            let _ = expr.clone().for_each_node_mut::<()>(
                &mut |n| {
                    found |= matches!(n, Expr::WindowFunction { .. });
                    Ok(())
                },
                &mut |_| Ok(()),
            );
            found
        }
        _ => false,
    });
    sel.unions.is_empty()
        && sel.ctes.is_empty()
        && sel.order_by.is_empty()
        && sel.offset.is_none()
        && !sel.limit_with_ties
        && !sel.distinct
        && sel.distinct_on.is_empty()
        && sel.group_by.is_none()
        && !sel.group_by_all
        && sel.having.is_none()
        && sel.locking.is_none()
        && !windowed
        && !crate::aggregate::uses_aggregate_ignoring_group_by(sel)
}
