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
//!
//! The clock family is folded to literals before a statement runs, so a
//! moved default gets the same folding; `clock_timestamp()` reads the
//! wall clock per row, which the select list cannot, and keeps its place.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, IdentityKind, InsertStatement, Literal, Overriding};
use spg_sql::ast::{SelectItem, SelectStatement, Statement};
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
        let mut drawn: Vec<(&ColumnSchema, Expr)> = Vec::new();
        let mut counter_stays = false;
        for c in schema.columns.iter().filter(|c| !listed(c)) {
            match self.volatile_default(cat, &schema.name, c) {
                Draw::Fixed => {}
                Draw::Moves(e) => drawn.push((c, e)),
                // a row's defaults are evaluated together in column order:
                // moving the others ahead of one that stays after the
                // source would reorder the row's own draws
                Draw::Stays => return Ok(()),
                Draw::Counter => counter_stays = true,
            }
        }
        if drawn.is_empty() || !self.select_calls_volatile(sel) {
            return Ok(());
        }
        // nothing the statement names draws from an unheld counter, but a
        // routine it calls may
        if counter_stays
            && (self.select_calls_routine(sel) || drawn.iter().any(|(_, e)| self.calls_routine(e)))
        {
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

    /// Whether the default of `col` is volatile, and if so whether the
    /// select list can carry it.
    fn volatile_default(&self, cat: &Catalog, table: &str, col: &ColumnSchema) -> Draw {
        if col.generated_stored_expr.is_some() {
            return Draw::Fixed;
        }
        if col.auto_increment {
            let key = crate::auto_counter::column_counter_sequence(cat, table, col);
            // a restart floor is applied by the counter, not by the sequence;
            // held: the statement draws from it elsewhere, so the order shows
            if col.auto_restart.is_some() || !crate::stmt_sequences::holds(&key) {
                return Draw::Counter;
            }
            return Draw::Moves(Expr::FunctionCall {
                syntax: CallSyntax::Written,
                name: String::from(crate::stmt_sequences::NEXTVAL_DRAW),
                args: alloc::vec![Expr::Literal(Literal::String(key))],
            });
        }
        let Some(text) = col.runtime_default.as_deref() else {
            return Draw::Fixed;
        };
        let Ok(mut stmt) =
            spg_sql::parser::parse_stored_statement(&alloc::format!("SELECT {text}"))
        else {
            return Draw::Stays;
        };
        let Some(e) = only_item(&mut stmt) else {
            return Draw::Stays;
        };
        if !self.expr_calls_volatile(e) {
            return Draw::Fixed;
        }
        // the select list reads the wall clock once per statement, and a
        // default reads it once per row
        let mut rest = e.clone();
        if self.blank_wall_clock_calls(&mut rest) {
            return if self.expr_calls_volatile(&rest) {
                Draw::Stays
            } else {
                Draw::Fixed
            };
        }
        // the rest of the clock family folds to the statement's readings, as
        // the source's own calls already have
        self.fold_clock_calls(&mut stmt);
        let Some(e) = only_item(&mut stmt) else {
            return Draw::Stays;
        };
        let mut e = core::mem::replace(e, Expr::Literal(Literal::Null));
        crate::stmt_sequences::rewrite_to_draws(&mut e);
        crate::operand_types::constant_calls::keep_stored(&mut e, cat);
        // a sequence call the statement holds no copy for cannot be drawn here
        if calls_sequence(&e) {
            Draw::Stays
        } else {
            Draw::Moves(e)
        }
    }

    /// Replace each `clock_timestamp()` call in `e` with NULL; whether
    /// there was one.
    fn blank_wall_clock_calls(&self, e: &mut Expr) -> bool {
        let cat = self.active_catalog();
        let mut found = false;
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::FunctionCall { name, .. } = n
                    && name.eq_ignore_ascii_case("clock_timestamp")
                    && cat.functions_on_path(name).is_empty()
                    && crate::clock::folds_clock_call(n, false)
                {
                    *n = Expr::Literal(Literal::Null);
                    found = true;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        found
    }

    fn select_calls_routine(&self, sel: &SelectStatement) -> bool {
        let mut sel = sel.clone();
        let mut found = false;
        let _ = crate::substitute::walk_select_exprs_mut(&mut sel, &mut |e| {
            found |= self.calls_routine(e);
            Ok(())
        });
        found
    }

    /// Whether `e`, its subqueries included, calls a routine the catalog
    /// defines.
    fn calls_routine(&self, e: &Expr) -> bool {
        let cat = self.active_catalog();
        let found = core::cell::Cell::new(false);
        let _ = e.clone().for_each_node_mut::<EngineError>(
            &mut |n| {
                if let Expr::FunctionCall { name, .. } = n {
                    found.set(found.get() | !cat.functions_on_path(name).is_empty());
                }
                Ok(())
            },
            &mut |sub| {
                found.set(found.get() | self.select_calls_routine(sub));
                Ok(())
            },
        );
        found.get()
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

enum Draw {
    /// not volatile: evaluating it after the source changes nothing
    Fixed,
    /// volatile, and the select list can carry it
    Moves(Expr),
    /// volatile, and only evaluated after the source
    Stays,
    /// a serial counter the statement holds no copy of
    Counter,
}

fn only_item(stmt: &mut Statement) -> Option<&mut Expr> {
    match stmt {
        Statement::Select(sel) if sel.items.len() == 1 => match sel.items.first_mut() {
            Some(SelectItem::Expr { expr, .. }) => Some(expr),
            _ => None,
        },
        _ => None,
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
