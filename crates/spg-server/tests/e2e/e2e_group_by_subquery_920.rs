//! GROUP BY over a correlated subquery, written out or by position, as
//! PostgreSQL 18.6 groups it: each row's subquery value is its key. It was
//! refused as a subquery using an ungrouped column, and the engine could
//! not evaluate such a key at all. A subquery reading a column that is not
//! a key is still refused. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn a_correlated_subquery_is_a_group_key() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table p (id int primary key)",
        "create table c (pid int references p)",
        "create table t (a int, b int)",
        "insert into t values (1, 10), (1, 20), (2, 30)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select (select conname::text from pg_constraint where oid = refobjid), count(*) \
             from pg_depend where classid = 'pg_trigger'::regclass group by 1",
            &["c_pid_fkey|4"][..],
        ),
        (
            "select (select max(b) from t t2 where t2.a = t.a) m, count(*) from t group by 1 order by 1",
            &["20|2", "30|1"],
        ),
        (
            "select (select max(b) from t t2 where t2.a = t.a) m, count(*) from t \
             group by (select max(b) from t t2 where t2.a = t.a) order by 1",
            &["20|2", "30|1"],
        ),
        (
            "select (select max(b) from t t2 where t2.a = t.a) + 1, count(*) from t group by 1 order by 1",
            &["21|2", "31|1"],
        ),
    ] {
        assert_eq!(q(&mut s, sql).unwrap(), want, "{sql}");
    }
    let e = err(
        &mut s,
        "select (select max(b) from t t2 where t2.a = t.b) m, count(*) from t group by a order by 1",
    );
    assert!(
        e.starts_with("42803 subquery uses ungrouped column \"t.b\""),
        "{e}"
    );
}
