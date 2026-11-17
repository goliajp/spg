//! A table ref's rows under the single-table conjuncts a join pushed down
//! to it.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, TableRef};
use spg_storage::{ColumnSchema, Row, Value};

use crate::eval::{self, EvalContext};
use crate::{Engine, EngineError};

impl Engine {
    /// A table ref's rows that pass `preds`, the single-table conjuncts a
    /// join pushed down to it. A stored table filters below the clone (an
    /// indexed `col = literal` seeks first); any other relation is
    /// materialised, then filtered, for its caller no longer applies them.
    pub(crate) fn materialise_table_ref_filtered(
        &self,
        tref: &TableRef,
        preds: &[&Expr],
    ) -> Result<(Vec<Row<'static>>, Vec<ColumnSchema>), EngineError> {
        let alias = tref.alias.as_deref().unwrap_or(tref.name.as_str());
        let stored = (tref.unnest_expr.is_none()
            && tref.generate_series_args.is_none()
            && tref.table_fn_call.is_none()
            && tref.lateral_subquery.is_none()
            && tref.as_of_segment.is_none())
        .then(|| {
            self.active_catalog()
                .get_written(&tref.name, tref.qualified)
        })
        .flatten();
        let Some(table) = stored.filter(|_| !preds.is_empty()) else {
            let (rows, cols) = self.materialise_table_ref(tref)?;
            let scan_sess = self.dml_session();
            let ctx = EvalContext::new(&cols, Some(alias))
                .with_catalog(self.active_catalog())
                .with_engine_session(self)
                .with_session(&scan_sess);
            let mut kept = Vec::with_capacity(rows.len());
            for row in rows {
                if preds_hold(preds, &row, &ctx)? {
                    kept.push(row);
                }
            }
            return Ok((kept, cols));
        };
        let cols = table.schema().columns.clone();
        // Index seek on the first `col = literal` predicate with a
        // BTree on that column.
        let mut seeded: Option<Vec<usize>> = None;
        for p in preds {
            if let Expr::Binary {
                lhs,
                op: spg_sql::ast::BinOp::Eq,
                rhs,
            } = p
            {
                // r1037 — the literal means whatever the COLUMN says it
                // means. This used to build the key straight from
                // `literal_to_value`, so a string literal was always TEXT:
                // on a `uuid` / `date` / `timestamp` column the seek looked
                // in a key space nothing lives in, found nothing, and the
                // JOIN returned no rows at all.
                //
                //   FROM s JOIN u ON u.id = s.uid WHERE s.k = '<uuid>'  ->  0
                //   the same with `::uuid` on the literal              ->  1
                //   the same predicate written in the ON clause        ->  1
                //
                // Round 564 fixed exactly this on the single-table seek and
                // recorded why it matters: creating an index changed the
                // answer. The JOIN peer's seek is a second copy of the same
                // decision that did not get the fix, so it now shares the
                // resolver instead of repeating it.
                let resolved = crate::index_access::resolve_col_literal_pair(
                    lhs.as_ref(),
                    rhs.as_ref(),
                    &cols,
                    alias,
                )
                .or_else(|| {
                    crate::index_access::resolve_col_literal_pair(
                        rhs.as_ref(),
                        lhs.as_ref(),
                        &cols,
                        alias,
                    )
                });
                // v7.40.11 — through the shared probe, which asks the
                // index what space its entries are in. Building the key
                // from the value alone probed a locale-collated tree
                // with raw text: the seek found nothing and the JOIN
                // returned the empty set on every shipped image.
                if let Some((pos, value)) = resolved
                    && let Some(idx) = table.index_on(pos)
                    && let Some(col) = cols.get(pos)
                    && let Some(key) = crate::index_access::probe_key_for_index(
                        table,
                        idx,
                        col,
                        &value,
                        self.sess().speaks_mysql,
                    )
                {
                    let mut ids = Vec::new();
                    let mut all_hot = true;
                    for loc in idx.lookup_eq(&key) {
                        match *loc {
                            spg_storage::RowLocator::Hot(i) => ids.push(i),
                            spg_storage::RowLocator::Cold { .. } => {
                                all_hot = false;
                                break;
                            }
                        }
                    }
                    if all_hot {
                        table.note_index_scan(idx, ids.len() as u64);
                        seeded = Some(ids);
                        break;
                    }
                }
            }
        }
        // a WHERE conjunct pushed down into a JOIN peer's scan is evaluated
        // here, and needs what the caller's context has: the catalog for a
        // `::regclass` or enum cast, the engine for a `::regrole`, the session.
        let scan_sess = self.dml_session();
        let ctx = EvalContext::new(&cols, Some(alias))
            .with_catalog(self.active_catalog())
            .with_engine_session(self)
            .with_session(&scan_sess);
        let mut out: Vec<Row<'static>> = Vec::new();
        let push_if =
            |row: &Row<'static>, out: &mut Vec<Row<'static>>| -> Result<(), EngineError> {
                if preds_hold(preds, row, &ctx)? {
                    out.push(row.clone());
                }
                Ok(())
            };
        match seeded {
            Some(ids) => {
                // an index entry can outlive its row: keep only the rows
                // the reader's snapshot sees, as the scan below does
                let snap = self.current_snapshot();
                for i in ids {
                    if !table.is_row_visible(i, &snap) {
                        continue;
                    }
                    if let Some(row) = table.rows().get(i) {
                        push_if(row, &mut out)?;
                    }
                }
            }
            None => {
                // v7.37.15 Phase B — visibility-gated full scan.
                let snap = self.current_snapshot();
                for (i, row) in table.scan_visible(&snap) {
                    push_if(row, &mut out)?;
                }
                // v7.35.1 (mailrs prod #6 follow-up) — cold-tier rows
                // were silently dropped from peer / non-indexed
                // materialised paths because `Table::rows()` only
                // surfaces the hot tier. Walk the table's unique
                // BTree(s) (each cold row appears exactly once per
                // such index — dedup-free) to lift every cold-tier
                // row through `Catalog::resolve_cold_locator` and
                // re-apply the same predicates.
                for row in self.iter_cold_rows_of_table(table) {
                    push_if(&row, &mut out)?;
                }
            }
        }
        Ok((out, cols))
    }
}

/// Whether every one of `preds` is true of `row`.
fn preds_hold(
    preds: &[&Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<bool, EngineError> {
    for p in preds {
        if !matches!(
            eval::eval_expr(p, row, ctx).map_err(EngineError::Eval)?,
            Value::Bool(true)
        ) {
            return Ok(false);
        }
    }
    Ok(true)
}
