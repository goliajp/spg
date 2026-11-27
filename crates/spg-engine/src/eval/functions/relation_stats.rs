//! The per-relation `pg_stat_get_*` functions, answered from the rows
//! `pg_stat_user_tables` and `pg_stat_user_indexes` report, so a function
//! and the view built on it in PostgreSQL cannot give two answers.

use spg_storage::{ColumnSchema, Row, Value};

use super::ids;
use crate::eval::EvalContext;

/// The column of `pg_stat_user_tables` and of `pg_stat_user_indexes` that
/// PostgreSQL's own definition of those views reads function `id` into,
/// or `None` for the index view where it reads that function for tables
/// only.
fn columns_of(id: u16) -> Option<(&'static str, Option<&'static str>)> {
    Some(match id {
        ids::pg_stat_get_numscans => ("seq_scan", Some("idx_scan")),
        ids::pg_stat_get_lastscan => ("last_seq_scan", Some("last_idx_scan")),
        ids::pg_stat_get_tuples_returned => ("seq_tup_read", Some("idx_tup_read")),
        // a table's own fetches are its bitmap heap scans', which SPG has
        // none of; the view's idx_tup_fetch adds its indexes' to them
        ids::pg_stat_get_tuples_fetched => ("", Some("idx_tup_fetch")),
        ids::pg_stat_get_tuples_inserted => ("n_tup_ins", None),
        ids::pg_stat_get_tuples_updated => ("n_tup_upd", None),
        ids::pg_stat_get_tuples_deleted => ("n_tup_del", None),
        ids::pg_stat_get_tuples_hot_updated => ("n_tup_hot_upd", None),
        ids::pg_stat_get_tuples_newpage_updated => ("n_tup_newpage_upd", None),
        ids::pg_stat_get_live_tuples => ("n_live_tup", None),
        ids::pg_stat_get_dead_tuples => ("n_dead_tup", None),
        ids::pg_stat_get_mod_since_analyze => ("n_mod_since_analyze", None),
        ids::pg_stat_get_ins_since_vacuum => ("n_ins_since_vacuum", None),
        ids::pg_stat_get_last_vacuum_time => ("last_vacuum", None),
        ids::pg_stat_get_last_autovacuum_time => ("last_autovacuum", None),
        ids::pg_stat_get_last_analyze_time => ("last_analyze", None),
        ids::pg_stat_get_last_autoanalyze_time => ("last_autoanalyze", None),
        ids::pg_stat_get_vacuum_count => ("vacuum_count", None),
        ids::pg_stat_get_autovacuum_count => ("autovacuum_count", None),
        ids::pg_stat_get_analyze_count => ("analyze_count", None),
        ids::pg_stat_get_autoanalyze_count => ("autoanalyze_count", None),
        _ => return None,
    })
}

/// Function `id` of relation `oid`, or `None` when `id` is not one of
/// these. A relation the views do not list (a system catalog, an oid
/// nothing has) reads as never touched: 0, or NULL for a time.
pub(super) fn relation_stat(
    id: u16,
    oid: Option<i64>,
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    let (table_col, index_col) = columns_of(id)?;
    let untouched = if table_col.starts_with("last_") {
        Value::Null
    } else {
        Value::BigInt(0)
    };
    let (Some(oid), Some(engine)) = (oid, ctx.engine) else {
        return Some(if oid.is_none() {
            Value::Null
        } else {
            untouched
        });
    };
    let cat = engine.active_catalog();
    let (cols, rows) = crate::system_catalog::synth_pg_stat_user_indexes(cat);
    if let Some(v) = index_col.and_then(|c| read(&cols, &rows, "indexrelid", oid, c)) {
        return Some(v);
    }
    if table_col.is_empty() {
        return Some(untouched);
    }
    // the server's counters, also for the private engine a catalog query runs in
    let shared = engine.observed_shared();
    let (cols, rows) = crate::system_catalog::synth_pg_stat_user_tables(
        cat,
        &shared.table_write_stats.lock(),
        &shared.table_maintenance_stats.lock(),
    );
    Some(read(&cols, &rows, "relid", oid, table_col).unwrap_or(untouched))
}

fn read(
    cols: &[ColumnSchema],
    rows: &[Row<'static>],
    key: &str,
    oid: i64,
    col: &str,
) -> Option<Value<'static>> {
    let k = cols.iter().position(|c| c.name == key)?;
    let c = cols.iter().position(|c| c.name == col)?;
    let row = rows
        .iter()
        .find(|r| matches!(r.values.get(k), Some(Value::BigInt(n)) if *n == oid))?;
    row.values.get(c).cloned()
}
