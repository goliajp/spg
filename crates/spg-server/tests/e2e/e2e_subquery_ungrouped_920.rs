//! 9.2.0 — a subquery inside a grouped query reads the grouped row only
//! through its grouping, as on PostgreSQL 18.6: a column it reads from the
//! outer query that the grouping does not cover is refused with 42803
//! `subquery uses ungrouped column`, pointed at in the subquery. SPG
//! answered 42703 `column "v" does not exist` once there were rows.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_reads_the_grouped_row_only_through_its_grouping() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table u(a int, v int)");
    ok(&mut s, "create table p(id int primary key, x int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(&mut s, "insert into u values (10,1),(30,2)");
    ok(&mut s, "insert into p values (1,5),(2,6)");
    for (sql, position) in [
        ("select sum(v), (select v) from t", 24),
        ("select k, (select v) from t group by k", 19),
        ("select k, 10 in (select v) from t group by k", 25),
        ("select k from t group by k order by (select v)", 45),
        ("select sum(v) from t having (select v) > 0", 37),
        (
            "select k, exists (select 1 from u where a = t.v) from t group by k",
            45,
        ),
        // the first of two, in one subquery or in two
        ("select k, (select v + t.v) from t group by k", 19),
        (
            "select k, coalesce((select v), (select t.v)) from t group by k",
            28,
        ),
        // every clause of the subquery, its joins and its union peers
        (
            "select k, (select 1 from u join p on p.id = t.v limit 1) from t group by k",
            45,
        ),
        (
            "select k, (select 1 from u, lateral (select t.v) s limit 1) from t group by k",
            45,
        ),
        ("select k, (select 1 union select v) from t group by k", 34),
        // a peer does not see the scope of the one before it
        (
            "select k, (select a from u union select v) from t group by k",
            41,
        ),
        (
            "select k, (select count(*) from u having count(*) > t.v) from t group by k",
            53,
        ),
        (
            "select k, (select a from u order by t.v limit 1) from t group by k",
            37,
        ),
        (
            "select k, (select count(*) from u group by t.v limit 1) from t group by k",
            44,
        ),
        // past a subquery the grouped query aggregates
        (
            "select k, sum((select count(*) from u where u.a = t.v)) + (select v) from t \
             group by k",
            67,
        ),
        // an aggregate that also reads the subquery's rows is the subquery's
        (
            "select k, (select max(a + t.v) from u) from t group by k",
            27,
        ),
        // through a nested subquery, past the scope of the one between
        (
            "select k, (select (select t.v) from u limit 1) from t group by k",
            27,
        ),
        (
            "select k, (select (select max(a) from u u2 where u2.a = t.v) from u limit 1) \
             from t group by k",
            57,
        ),
        (
            "select t.k, (select p.x from p where p.id = t.v) from t join p on p.id = t.k \
             group by t.k",
            45,
        ),
    ] {
        let (code, msg, got) = refused(&mut s, sql);
        assert_eq!(code, "42803", "{sql}");
        assert_eq!(
            msg, "subquery uses ungrouped column \"t.v\" from outer query",
            "{sql}"
        );
        assert_eq!(got, Some(position.to_string()), "{sql}");
    }
    // a grouped column, a name the subquery's own table has (by its alias,
    // or in a subquery between), and a subquery in an aggregate's argument,
    // which reads the input rows, are readable; `+ k` keeps a subquery
    // correlated, as one that is not is computed before grouping
    for (sql, want) in [
        (
            "select k, sum((select count(*) from u where u.a = t.v)) from t group by k order by 1",
            vec!["1|1", "2|1"],
        ),
        (
            "select k, string_agg((select 'x' from u where a = t.v), ',' order by t.v) from t \
             group by k order by 1",
            vec!["1|x", "2|x"],
        ),
        (
            "select k, (select x.v from u x where x.a = 10) from t group by k order by 1",
            vec!["1|1", "2|1"],
        ),
        (
            "select k, (select (select u.v) from u where a = 10) from t group by k order by 1",
            vec!["1|1", "2|1"],
        ),
        (
            "select k, (select (select v + k) from u where a = 10) from t group by k order by 1",
            vec!["1|2", "2|3"],
        ),
        (
            "select k, (select t.v + k from u t where a = 10) from t group by k order by 1",
            vec!["1|2", "2|3"],
        ),
        (
            "select k, (select k) from t group by k order by 1",
            vec!["1|1", "2|2"],
        ),
        (
            "select k, (select max(a) from u where a = v) from t group by k order by 1",
            vec!["1|NULL", "2|NULL"],
        ),
        (
            "select k, (select count(*) from u where a = t.k + v) from t group by k order by 1",
            vec!["1|0", "2|0"],
        ),
        (
            "select k, (select v from u where a = 10) from t group by k order by 1",
            vec!["1|1", "2|1"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
