//! How far a SELECT reads: PG stops at OFFSET + LIMIT rows, and runs a
//! WHERE row by row with the target list it feeds.

use super::*;

/// How many rows the arms of a UNION ALL need make, when nothing over the
/// whole of it reorders or merges them.
pub(super) fn union_all_cap(stmt: &SelectStatement) -> Option<usize> {
    let all = stmt
        .unions
        .iter()
        .all(|(k, _)| matches!(k, spg_sql::ast::UnionKind::All));
    if !all || !stmt.order_by.is_empty() || stmt.limit_with_ties {
        return None;
    }
    let limit = usize::try_from(stmt.limit_literal()?).ok()?;
    // LIMIT 0 reads nothing, not even the rows OFFSET would skip
    if limit == 0 {
        return Some(0);
    }
    Some(limit + stmt.offset_literal().map_or(0, |o| o as usize))
}

pub(super) fn limit_expr(n: usize) -> spg_sql::ast::LimitExpr {
    spg_sql::ast::LimitExpr::Literal(u32::try_from(n).unwrap_or(u32::MAX))
}

/// A WHERE that can run row by row with the projection: grouping, aggregates
/// and a set-returning item need every row it keeps first.
pub(super) fn fuses_where(eng: &Engine, stmt: &SelectStatement) -> bool {
    !aggregate::uses_aggregate_in(stmt, eng.sess().speaks_mysql)
        && !stmt
            .items
            .iter()
            .any(|i| matches!(i, SelectItem::Expr { expr, .. } if eng.expr_contains_srf(expr)))
}

impl Engine {
    /// The projection of materialised rows, each row's pending WHERE just
    /// before it, as PG runs them: a volatile call in both sees them
    /// interleave, and the rows past OFFSET + LIMIT are never read. Returns
    /// the rows kept and what they project to.
    pub(super) fn project_rows(
        &self,
        stmt: &SelectStatement,
        rows: Vec<Row<'static>>,
        pending: Option<&Expr>,
        projection: &[ProjectedItem],
        ctx: &EvalContext<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<(Vec<Row<'static>>, Vec<Row<'static>>), EngineError> {
        let cap = projection_cap(stmt);
        let mut marks = self.filter_mark_recorder(stmt);
        let mut memo = memoize::MemoizeCache::default();
        let (mut kept, mut projected) = (Vec::new(), Vec::with_capacity(rows.len()));
        // an item no row can change is evaluated once; one that fails is
        // left to the row loop, so its error keeps the interpreter's wording
        let consts: Vec<Option<Value<'static>>> = projection
            .iter()
            .map(|p| crate::eval::compiled::constant_projection_value(&p.expr, ctx))
            .collect();
        for (i, row) in rows.into_iter().enumerate() {
            if cap.is_some_and(|c| projected.len() >= c) {
                break;
            }
            cancel.check()?;
            if let Some(w) = pending {
                let v = self.eval_expr_with_correlated(w, &row, ctx, cancel, Some(&mut memo))?;
                if !matches!(v, Value::Bool(true)) {
                    continue;
                }
            }
            let _mysql_row = ctx
                .mysql_dialect
                .then(|| crate::mysql_truncation::at_row(projected.len() + 1));
            let mut vals = Vec::with_capacity(projection.len());
            for (p, c) in projection.iter().zip(&consts) {
                vals.push(match c {
                    Some(v) => v.clone(),
                    None => {
                        self.eval_expr_with_correlated(&p.expr, &row, ctx, cancel, Some(&mut memo))?
                    }
                });
            }
            projected.push(Row::new(vals));
            kept.push(row);
            self.mark_row(&mut marks, i);
        }
        self.finish_pass_marks(marks);
        Ok((kept, projected))
    }
}

/// How many rows a projection need make when nothing after it reorders or
/// merges them: PG stops evaluating the target list once OFFSET + LIMIT rows
/// are out, so a volatile item (`nextval`) runs no further.
pub(super) fn projection_cap(stmt: &SelectStatement) -> Option<usize> {
    if !stmt.order_by.is_empty()
        || stmt.distinct
        || !stmt.distinct_on.is_empty()
        || stmt.limit_with_ties
        || select_has_window(stmt)
    {
        return None;
    }
    let limit = usize::try_from(stmt.limit_literal()?).ok()?;
    // LIMIT 0 reads nothing, not even the rows OFFSET would skip
    if limit == 0 {
        return Some(0);
    }
    Some(limit + stmt.offset_literal().map_or(0, |o| o as usize))
}
