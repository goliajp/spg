//! 9.2.0 — a column the grouping does not cover is pointed at where
//! PostgreSQL 18.6 points: its first reference outside an aggregate, in
//! the select list, then ORDER BY, then HAVING. SPG pointed at the first
//! place the name was written, often inside the aggregate itself.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_ungrouped_column_is_pointed_at_outside_its_aggregates() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int, w int)");
    for (sql, position) in [
        ("select sum(v), v + v from t", 16),
        ("select v, sum(v) from t", 8),
        ("select sum(v) + v from t", 17),
        ("select max(w), w * 2, v from t group by v", 16),
        ("select coalesce(sum(v), v) from t", 25),
        // FILTER and WITHIN GROUP belong to their aggregate
        ("select sum(v) filter (where v > 0), v from t", 37),
        ("select string_agg(v::text, ',' order by v), v from t", 45),
        (
            "select percentile_cont(0.5) within group (order by v), v from t",
            56,
        ),
        // ORDER BY is checked before HAVING, both after the select list
        ("select sum(k) from t group by v having k > 0", 40),
        ("select sum(k) from t group by v order by k", 42),
        (
            "select sum(k) from t group by v having k > 0 order by k",
            55,
        ),
        ("select sum(w), k from t group by v having w > 0", 16),
        // a qualified or quoted reference, at its qualifier
        ("select sum(t.v), t.v from t group by k", 18),
        ("select x.v, sum(x.v) from t x", 8),
        ("select sum(v), \"v\" from t", 16),
        // WHERE and a CTE's own select are not the grouped list
        ("select max(v), v from t where v > 0 group by w", 16),
        ("with c as (select k from t) select sum(k), k from t", 44),
    ] {
        let (code, _, got) = refused(&mut s, sql);
        assert_eq!(code, "42803", "{sql}");
        assert_eq!(got, Some(position.to_string()), "{sql}");
    }
}
