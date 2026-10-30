//! 9.2.0 — pg_get_viewdef names every output column that is not a bare
//! column of the same name, as PostgreSQL 18.6 does: `count(*) AS count`,
//! `COALESCE(...) AS "coalesce"`. SPG wrote the expression alone.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_view_column_is_named_where_its_expression_is_not_a_column() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int, s text)");
    ok(&mut s, "create view a1 as select count(*), sum(v) from t");
    ok(
        &mut s,
        "create view a2 as select coalesce(s, 'x'), s::int, k, t.v, now(), k + 1 from t",
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('a1')"),
        vec![" SELECT count(*) AS count,\n    sum(v) AS sum\n   FROM t;"]
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('a2')"),
        vec![
            " SELECT COALESCE(s, 'x'::text) AS \"coalesce\",\n    (s)::integer AS s,\n    k,\n    \
             v,\n    now() AS now,\n    (k + 1) AS \"?column?\"\n   FROM t;"
        ]
    );
}
