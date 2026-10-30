//! 9.2.0 — a derived table or LATERAL subquery joined to the left of it
//! runs its own WITH clause, as on PostgreSQL 18.6. SPG failed with
//! `relation "w" does not exist`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_joined_subquery_runs_its_own_with_clause() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    for (sql, want) in [
        (
            "select k, x.* from t, (with w as (select 1 as z) select z from w) x order by 1, 2",
            vec!["1|1", "1|1", "2|1"],
        ),
        (
            "select k, x.* from t cross join (with w as (select 1 as z) select z from w) x \
             order by 1, 2",
            vec!["1|1", "1|1", "2|1"],
        ),
        (
            "select k, x.* from t, lateral (with w as (select t.v + 1 as z) select z from w) x \
             order by 1, 2",
            vec!["1|11", "1|21", "2|31"],
        ),
        (
            "select k, x.* from t join lateral (with w as (select t.v + 1 as z) select z from w) x \
             on true order by 1, 2",
            vec!["1|11", "1|21", "2|31"],
        ),
        // a column the WITH query reads from the left keeps its name
        (
            "select k, x.* from t, lateral (with w as (select k) select w.k + t.v as z from w) x \
             order by 1, 2",
            vec!["1|11", "1|21", "2|32"],
        ),
        (
            "select k, x.* from t, lateral (with w as (select t.v as z) select z from w \
             union all select 0) x order by 1, 2",
            vec!["1|0", "1|0", "1|10", "1|20", "2|0", "2|30"],
        ),
        (
            "select k, x.* from t, lateral (with w as materialized (select t.v as z) \
             select z from w) x order by 1, 2",
            vec!["1|10", "1|20", "2|30"],
        ),
        (
            "select k, x.* from t, lateral (with w as (select v as z from t t2 where t2.k = t.k) \
             select max(z) m from w) x order by 1, 2",
            vec!["1|20", "1|20", "2|30"],
        ),
        (
            "select k, x.* from t, lateral (with recursive r(n) as (select t.k union all \
             select n + 1 from r where n < 3) select count(*) c from r) x order by 1, 2",
            vec!["1|3", "1|3", "2|2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

/// A data-modifying WITH query below the top level is refused at its name.
#[test]
fn a_nested_modifying_with_query_is_refused_at_its_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int)");
    ok(&mut s, "insert into t values (1)");
    ok(&mut s, "create table u(a int)");
    for (sql, at) in [
        (
            "select k, x.* from t, lateral (with w as (insert into u values (1) returning a) select a from w) x",
            "37",
        ),
        (
            "select (with w as (delete from u returning a) select count(*) from w)",
            "14",
        ),
        (
            "select * from (with v as (select 1), w(z) as (update u set a = 2 returning a) select z from w) s",
            "38",
        ),
        (
            "select exists (with ww as (insert into u values (3) returning a) select 1 from ww)",
            "21",
        ),
        (
            "select 1 where 1 in (with \"W\" as (delete from u returning a) select a from \"W\")",
            "27",
        ),
    ] {
        let (code, msg, position) = refused(&mut s, sql);
        assert_eq!(code, "0A000", "{sql}");
        assert_eq!(
            msg,
            "WITH clause containing a data-modifying statement must be at the top level"
        );
        assert_eq!(position.as_deref(), Some(at), "{sql}");
    }
}
