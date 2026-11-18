//! `ORDER BY v <-> q LIMIT k` answered by an HNSW index.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, Literal, SelectStatement};
use spg_storage::{ColumnSchema, NswMetric, Table};

use crate::eval::{self, EvalContext};

/// The distance an HNSW index built with operator class `opclass` orders
/// by, and so builds its graph with: pgvector's `vector_`, `halfvec_` and
/// SPG's `sq8_` families, L2 when none is named. `None` for a class none
/// of `<->`, `<#>`, `<=>` orders by (`vector_l1_ops`).
/// pgvector's `hnsw.ef_search` as the session set it, its default where
/// the value is not one pgvector accepts (1 to 1000).
pub(crate) fn ef_search(setting: Option<&str>) -> usize {
    setting
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| (1..=1000).contains(n))
        .unwrap_or(40)
}

pub(crate) fn hnsw_metric(opclass: Option<&str>) -> Option<NswMetric> {
    let Some(class) = opclass else {
        return Some(NswMetric::L2);
    };
    let class = class
        .rsplit('.')
        .next()
        .unwrap_or(class)
        .to_ascii_lowercase();
    let family = ["vector_", "halfvec_", "sq8_"]
        .iter()
        .find_map(|p| class.strip_prefix(p))?;
    match family {
        "l2_ops" => Some(NswMetric::L2),
        "ip_ops" => Some(NswMetric::InnerProduct),
        "cosine_ops" => Some(NswMetric::Cosine),
        _ => None,
    }
}

/// Look for `ORDER BY col <dist-op> literal LIMIT k` against an
/// NSW-indexed vector column. Recognised distance ops: `<->` (L2),
/// `<#>` (inner product), `<=>` (cosine). When a WHERE clause is
/// present, the planner does an "over-fetch and filter" pass — it
/// asks the graph for `k * over_fetch` candidates, evaluates WHERE
/// against each, and trims back to `k`. Returns the row indices in
/// ascending-distance order when the plan applies.
pub(crate) fn try_nsw_knn(
    stmt: &SelectStatement,
    catalog: &spg_storage::Catalog,
    table: &Table,
    schema_cols: &[ColumnSchema],
    table_alias: &str,
    snapshot: &spg_storage::snapshot::Snapshot,
    ef_search: usize,
) -> Option<Vec<usize>> {
    if stmt.distinct {
        return None;
    }
    let limit = usize::try_from(stmt.limit_literal()?).ok()?;
    if limit == 0 {
        return None;
    }
    // v6.4.0 — NSW kNN dispatch needs a single ORDER BY key on the
    // distance metric. Multi-key ORDER BY falls through to the
    // generic sort path.
    if stmt.order_by.len() != 1 {
        return None;
    }
    let order = &stmt.order_by[0];
    // NSW kNN returns rows ascending by distance — DESC inverts the
    // natural order, so the planner can't handle it without a sort
    // pass. Fall back to the generic ORDER BY path.
    if order.desc {
        return None;
    }
    let Expr::Binary { lhs, op, rhs } = &order.expr else {
        return None;
    };
    // an index answers only the distance its operator class orders by;
    // PostgreSQL scans for the others, and so does this
    let metric = match op {
        BinOp::L2Distance => spg_storage::NswMetric::L2,
        BinOp::InnerProduct => spg_storage::NswMetric::InnerProduct,
        BinOp::CosineDistance => spg_storage::NswMetric::Cosine,
        _ => return None,
    };
    // Accept both `col <op> literal` and `literal <op> col`.
    let ((Expr::Column(col), literal) | (literal, Expr::Column(col))) =
        (lhs.as_ref(), rhs.as_ref())
    else {
        return None;
    };
    if let Some(q) = &col.qualifier
        && q != table_alias
    {
        return None;
    }
    let col_pos = schema_cols.iter().position(|s| s.name == col.name)?;
    let query = literal_to_vector(literal)?;
    // a query of another dimension is an error the general path raises
    let spg_storage::DataType::Vector { dim, .. } = schema_cols[col_pos].ty else {
        return None;
    };
    if usize::try_from(dim).ok() != Some(query.len()) {
        return None;
    }
    let idx = table.indices().iter().find(|i| {
        let class = catalog.index_opclasses(&i.name).first().cloned().flatten();
        i.column_position == col_pos
            && matches!(&i.kind, spg_storage::IndexKind::Nsw(g) if g.metric == metric)
            && hnsw_metric(class.as_deref()) == Some(metric)
    })?;
    if let Some(where_expr) = &stmt.where_ {
        // Over-fetch and filter. The factor (10×) is a heuristic that
        // covers typical selectivity for the corpus tests; v2.x will
        // make it configurable.
        let over_fetch = limit.saturating_mul(10).max(NSW_OVER_FETCH_FLOOR);
        let candidates =
            spg_storage::nsw_query_with_ef(table, &idx.name, &query, over_fetch, ef_search, metric);
        let ctx = EvalContext::new(schema_cols, Some(table_alias));
        let mut kept: Vec<usize> = Vec::with_capacity(limit);
        for i in candidates {
            // Phase C.3 step 2c — MVCC read gate. Skip hot rows this
            // snapshot cannot see so an in-place writer's dead/old
            // version never surfaces on the NSW kNN fast path, and an
            // invisible row never counts toward LIMIT. No-op today.
            if !table.is_row_visible(i, snapshot) {
                continue;
            }
            let row = &table.rows()[i];
            let cond = eval::eval_expr(where_expr, row, &ctx).ok()?;
            if crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect).ok()? {
                kept.push(i);
                if kept.len() >= limit {
                    break;
                }
            }
        }
        table.note_index_scan(idx, kept.len() as u64);
        Some(kept)
    } else {
        // the WHERE-less kNN path drops rows this snapshot cannot see too
        let kept: Vec<usize> =
            spg_storage::nsw_query_with_ef(table, &idx.name, &query, limit, ef_search, metric)
                .into_iter()
                .filter(|&i| table.is_row_visible(i, snapshot))
                .collect();
        table.note_index_scan(idx, kept.len() as u64);
        Some(kept)
    }
}

/// The least kNN over-fetch under a WHERE, so `LIMIT 1` survives rejections.
const NSW_OVER_FETCH_FLOOR: usize = 32;

/// Pull a `Vec<f32>` out of a literal-or-cast expression. Returns
/// `None` for anything we can't fold at plan time.
fn literal_to_vector(e: &Expr) -> Option<Vec<f32>> {
    // `'[1,2]'` and `'[1,2]'::vector` are how a query vector is written;
    // a cast to anything else (`::halfvec`) is not this operator's operand
    match e {
        Expr::Literal(Literal::Vector(v)) => Some(v.clone()),
        Expr::Literal(Literal::String(s)) => crate::eval::parse_vector_text(s),
        Expr::Cast {
            expr,
            target: spg_sql::ast::CastTarget::Vector,
        } => literal_to_vector(expr),
        _ => None,
    }
}
