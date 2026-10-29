//! 9.2.0 — window functions over a grouped query, as PostgreSQL 18.6 runs
//! them. A column the grouping does not cover, read by a window or beside
//! one, is refused as ungrouped; SPG answered `column "v" does not exist`.
//! A column a primary key licenses can be read beside a window. And an
//! aggregate inside CASE no longer sends the statement round the rewrite
//! for ever: the server's stack overflowed and the whole process aborted.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_window_over_a_grouped_query_reads_only_grouped_columns() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int, w int)");
    ok(
        &mut s,
        "insert into t values (1,10,100),(2,20,100),(3,30,200)",
    );
    ok(&mut s, "create table p(id int primary key, v int, w int)");
    ok(
        &mut s,
        "insert into p values (1,10,100),(2,20,100),(3,30,200)",
    );
    for (sql, column, position) in [
        ("select count(*), sum(v) over () from t", "t.v", 22),
        ("select sum(v) over (), v from t group by w", "t.v", 12),
        (
            "select w, count(*) over (order by k) from t group by w",
            "t.k",
            35,
        ),
        (
            "select w, count(*) over (partition by k) from t group by w",
            "t.k",
            39,
        ),
        (
            "select w, sum(max(v)) filter (where k > 0) over () from t group by w",
            "t.k",
            37,
        ),
        (
            "select w, lag(v) over (order by w) from t group by w",
            "t.v",
            15,
        ),
        (
            "select k, sum(v) over () from t group by k order by k",
            "t.v",
            15,
        ),
        (
            "select w, k2, count(*) over () from p, lateral (select 1 as k2) l group by w",
            "l.k2",
            11,
        ),
        // the first one written
        (
            "select w, v * 2 + id, count(*) over () from p group by w",
            "p.v",
            11,
        ),
        (
            "select w, id, v, count(*) over () from p group by w",
            "p.id",
            11,
        ),
    ] {
        let (code, msg, got) = refused(&mut s, sql);
        assert_eq!(code, "42803", "{sql}");
        assert_eq!(
            msg,
            format!(
                "column \"{column}\" must appear in the GROUP BY clause or be used in an aggregate function"
            ),
            "{sql}"
        );
        assert_eq!(got, Some(position.to_string()), "{sql}");
    }
    for (sql, want) in [
        (
            "select w, sum(sum(v)) over () from t group by w order by w",
            vec!["100|60", "200|60"],
        ),
        (
            "select w, max(v), row_number() over (order by max(v) desc) from t group by w order by w",
            vec!["100|20|2", "200|30|1"],
        ),
        // the primary key licenses the table's other columns
        (
            "select id, v, sum(w) over () from p group by id order by id",
            vec!["1|10|400", "2|20|400", "3|30|400"],
        ),
        (
            "select id, v + 1, rank() over (order by v) from p group by id order by id",
            vec!["1|11|1", "2|21|2", "3|31|3"],
        ),
        (
            "select w, sum(v) as s, rank() over (order by w) from p group by w order by s, w",
            vec!["100|30|1", "200|30|2"],
        ),
        (
            "select w, case when sum(v) > 15 then 1 else 0 end, rank() over (order by w) \
             from p group by w order by w",
            vec!["100|1|1", "200|1|2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // the server is still there
    assert_eq!(ok(&mut s, "select 1"), vec!["1"]);
}
