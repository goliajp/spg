//! 9.2.0 — a view over one relation prints its columns bare.
//!
//! `pg_get_viewdef` of `CREATE VIEW v2 AS SELECT x.id, x.v FROM pp x WHERE
//! x.id > 1` kept `x.` on every column, and `pg_views.definition` and
//! `pg_matviews.definition` were the stored text on one line. PostgreSQL
//! 18.6 writes a single relation's columns unqualified, and both catalog
//! views carry what `pg_get_viewdef` says.

use crate::common;
use crate::e2e_error_position_900::{open, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn a_single_relation_view_prints_bare_columns() {
    let dir = common::tmp_base().join(format!("spg-e2e-viewdef-one-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE pp (id int, v text)",
        "CREATE TABLE qq (id int, w text)",
        "CREATE VIEW v1 AS SELECT pp.id FROM pp",
        "CREATE VIEW v2 AS SELECT x.id, x.v FROM pp x WHERE x.id > 1",
        "CREATE VIEW v3 AS SELECT pp.id, qq.w FROM pp JOIN qq ON pp.id = qq.id",
        "CREATE VIEW v4 AS SELECT id FROM pp ORDER BY pp.v",
        "CREATE MATERIALIZED VIEW mv AS SELECT x.id FROM pp x WHERE x.id > 1",
    ] {
        run(&mut s, sql);
    }
    let v2 = " SELECT id,\n    v\n   FROM pp x\n  WHERE (id > 1);";
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('v1'::regclass)",
            " SELECT id\n   FROM pp;",
        ),
        ("SELECT pg_get_viewdef('v2'::regclass)", v2),
        (
            "SELECT pg_get_viewdef('v4'::regclass)",
            " SELECT id\n   FROM pp\n  ORDER BY v;",
        ),
        ("SELECT definition FROM pg_views WHERE viewname = 'v2'", v2),
        (
            "SELECT definition FROM pg_matviews",
            " SELECT id\n   FROM pp x\n  WHERE (id > 1);",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // a join keeps its qualifiers
    assert!(
        ok(&mut s, "SELECT pg_get_viewdef('v3'::regclass)")[0]
            .starts_with(" SELECT pp.id,\n    qq.w")
    );
}
