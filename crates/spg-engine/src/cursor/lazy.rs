//! A cursor over one table that produces its rows as they are fetched.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CursorDirection, Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{OidClass, Row};

use super::LazyScan;
use crate::{ColumnSchema, EngineError};

/// Whether the query's list and WHERE are made of the row's own columns
/// and operators on them, which need nothing of the executor.
fn reads_its_row_alone(s: &SelectStatement, columns: &[ColumnSchema]) -> bool {
    let mut alone = true;
    let mut look = |e: &Expr| {
        crate::describe::walk_expr(e, &mut |n| {
            alone &= match n {
                Expr::Literal(_)
                | Expr::Binary { .. }
                | Expr::Unary { .. }
                | Expr::IsNull { .. } => true,
                Expr::Column(c) => columns.iter().any(|s| s.name.eq_ignore_ascii_case(&c.name)),
                _ => false,
            };
        });
    };
    for item in &s.items {
        if let SelectItem::Expr { expr, .. } = item {
            look(expr);
        }
    }
    s.where_.iter().for_each(look);
    alone
}

impl crate::Engine {
    /// The columns a lazy cursor answers.
    pub(super) fn lazy_columns(
        &self,
        sel: &SelectStatement,
        scols: &[ColumnSchema],
        alias: &str,
    ) -> Result<Vec<ColumnSchema>, EngineError> {
        let projection = crate::select::build_projection(
            &sel.items,
            scols,
            alias,
            self.sess().speaks_mysql,
            Some(self.active_catalog()),
        )?;
        let shown = |pi: crate::select::ProjectedItem| {
            let mut c = ColumnSchema::new(pi.output_name, pi.ty, pi.nullable);
            c.user_enum_type = pi.user_enum_type;
            c.collation_name = pi.collation_name;
            c.mysql_fsp = pi.mysql_fsp;
            c
        };
        Ok(projection.into_iter().map(shown).collect())
    }

    /// What a lazy cursor's query is refused for, as the statement itself
    /// would be, before a row is read.
    pub(super) fn check_lazy(&mut self, s: &SelectStatement) -> Result<(), EngineError> {
        let mut probe = s.clone();
        probe.limit = Some(spg_sql::ast::LimitExpr::Literal(0));
        self.cursor_rows(Statement::Select(probe)).map(|_| ())
    }

    /// The scan shape a [`LazyScan`] cursor can serve, or `None` when the
    /// query needs its whole input before it can answer the first row.
    ///
    /// Everything excluded here either reorders rows (ORDER BY), folds
    /// them (GROUP BY, aggregates, DISTINCT), reads a second source
    /// (join, set operation, CTE, subquery), or expands one input row
    /// into several (SRF in FROM). A cursor over any of those keeps
    /// today's DECLARE-time materialisation.
    ///
    /// Cold-tier rows are excluded too: the generic scan walks them
    /// after the hot tier through the PK index, so resuming across the
    /// boundary would need a second kind of position. A table that has
    /// spilled to cold segments keeps the eager path.
    pub(super) fn lazy_scan_shape<'a>(
        &self,
        query: &'a spg_sql::ast::Statement,
        hold: bool,
    ) -> Option<(&'a SelectStatement, String, String)> {
        // WITH HOLD outlives its transaction, and PG materializes those
        // at COMMIT precisely so a held cursor cannot see later changes.
        // Producing rows on demand after that point would show them.
        if hold {
            return None;
        }
        let spg_sql::ast::Statement::Select(s) = query else {
            return None;
        };
        if !s.ctes.is_empty()
            || s.distinct
            || s.group_by.is_some()
            || s.group_by_all
            || s.having.is_some()
            || !s.unions.is_empty()
            || !s.order_by.is_empty()
            || s.limit.is_some()
            || s.offset.is_some()
            || s.limit_with_ties
        {
            return None;
        }
        if s.locking.is_some() || !s.distinct_on.is_empty() {
            return None;
        }
        let from = s.from.as_ref()?;
        if !from.joins.is_empty() {
            return None;
        }
        let p = &from.primary;
        if p.unnest_expr.is_some()
            || p.generate_series_args.is_some()
            || p.table_fn_call.is_some()
            || p.lateral_subquery.is_some()
            || p.as_of_segment.is_some()
            || p.jsonb_each_text_arg.is_some()
            || p.rows_from.is_some()
            || p.scalar_fn_item
        {
            return None;
        }
        let table = self.active_catalog().get(&p.name)?;
        let schema = table.schema();
        if table.has_cold_rows_fast()
            || schema.row_security
            || crate::partition::has_children(self.active_catalog(), &schema.name)
            || !reads_its_row_alone(s, &schema.columns)
        {
            return None;
        }
        let alias = p.alias.as_deref().unwrap_or(p.name.as_str());
        Some((s, p.name.clone(), String::from(alias)))
    }

    /// Produce up to `want` more rows for a lazy cursor, appending them
    /// to `rows` and advancing the scan position. `want` of `None` means
    /// "the rest of the table" (FETCH ALL, and the backward-from-the-end
    /// directions that need to know where the end is).
    ///
    /// An error here surfaces from the FETCH that hit it, which is where
    /// PG raises it too — a cursor over `100/(100 - id)` hands back the
    /// first 99 rows and fails on the batch that reaches row 100.
    pub(super) fn cursor_fill(
        &self,
        lz: &mut LazyScan,
        want: Option<usize>,
        rows: &mut Vec<Row<'static>>,
    ) -> Result<(), EngineError> {
        if lz.done {
            return Ok(());
        }
        let Some(table) = self.active_catalog().get(&lz.table) else {
            // The table went away under an open cursor. Nothing more to
            // produce; what was already fetched stays fetched.
            lz.done = true;
            return Ok(());
        };
        let cols = table.schema().columns.clone();
        let ctx = self.ev_ctx(&cols, Some(lz.alias.as_str()));
        let projection = crate::select::build_projection(
            &lz.stmt.items,
            &cols,
            lz.alias.as_str(),
            self.sess().speaks_mysql,
            Some(self.active_catalog()),
        )?;
        // Same ceiling the materialising path charges through the
        // executor. Without it a cursor would be the one way to build an
        // unbounded row set with `SPG_MAX_QUERY_BYTES` set — the budget
        // lives in the query executor this path deliberately skips.
        // One budget per batch: a FETCH is a statement, so what it caps
        // is how much a single FETCH may produce, and `FETCH ALL` over a
        // huge table trips it exactly like the bare SELECT would.
        let mut budget = crate::bytebudget::ByteBudget::new(self.max_query_bytes);
        let mut produced = 0usize;
        let mut hit_end = true;
        let key = &table.schema().name;
        let oid = self.active_catalog().oid_of(OidClass::Table, key);
        let oid = oid.unwrap_or(0);
        let start = match lz.last_rowid {
            None => 0,
            Some(last) => table.resume_slot_after(last, lz.slot_hint),
        };
        for (i, row) in table.scan_visible_from(start, &lz.snapshot) {
            if want.is_some_and(|w| produced >= w) {
                hit_end = false;
                break;
            }
            // Advance before the row is evaluated, not after: an error
            // here escapes with rows already appended, and a position
            // that still pointed behind them would hand those rows out
            // twice if the cursor were fetched again. It cannot be
            // today — the error aborts the transaction — but the state
            // it leaves behind should not depend on that.
            if let Some(&rid) = table.rowids().get(i) {
                lz.last_rowid = Some(rid);
                lz.slot_hint = i + 1;
            }
            if let Some(w) = &lz.stmt.where_ {
                let cond = crate::eval::eval_expr(w, row, &ctx).map_err(EngineError::Eval)?;
                if !crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect)? {
                    continue;
                }
            }
            let mut values = Vec::with_capacity(projection.len());
            for pi in &projection {
                values
                    .push(crate::eval::eval_expr(&pi.expr, row, &ctx).map_err(EngineError::Eval)?);
            }
            budget.charge(crate::bytebudget::approx_values_bytes(&values))?;
            let id = table.rowids().get(i).map_or(0, |r| r.0);
            values.extend(super::current_of::hidden(oid, id));
            rows.push(Row::new(values));
            produced += 1;
        }
        if hit_end {
            lz.done = true;
        }
        Ok(())
    }

    /// How many rows of the result `d` needs to be answerable. `None`
    /// means the whole thing; `Some(0)` means the motion stays inside
    /// what has already been produced.
    pub(super) fn lazy_need(d: CursorDirection, pos: usize) -> Option<usize> {
        match d {
            CursorDirection::Next => Some(pos + 1),
            CursorDirection::Count(k) if k >= 0 => Some(pos.saturating_add(k as usize)),
            CursorDirection::Relative(k) if k >= 0 => Some(pos.saturating_add(k as usize)),
            CursorDirection::Absolute(k) if k >= 0 => Some(k as usize),
            CursorDirection::First => Some(1),
            // Everything else either walks backward through rows already
            // produced, or needs the end of the set to be known.
            CursorDirection::Prior
            | CursorDirection::Backward(_)
            | CursorDirection::BackwardAll
            | CursorDirection::Count(_)
            | CursorDirection::Relative(_)
            | CursorDirection::Absolute(_) => Some(0),
            CursorDirection::All | CursorDirection::Last => None,
        }
    }
}
