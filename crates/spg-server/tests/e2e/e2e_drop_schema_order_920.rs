//! 9.2.0 — `DROP SCHEMA` lists what the schema holds in the order it was
//! made, as PostgreSQL does, in the refusal and in what CASCADE took. The
//! list was grouped by kind. Expected values are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const MADE: [(&str, &str); 10] = [
    ("sequence", "sl.q1"),
    ("function", "sl.f()"),
    ("table", "sl.t"),
    ("type", "sl.e"),
    ("view", "sl.v"),
    ("function", "sl.ag(integer)"),
    ("type", "sl.d"),
    ("sequence", "sl.q2"),
    ("materialized view", "sl.mv"),
    ("collation", "sl.c"),
];

#[test]
fn a_schemas_objects_are_listed_in_the_order_they_were_made() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA sl",
        "CREATE SEQUENCE sl.q1",
        "CREATE FUNCTION sl.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE TABLE sl.t (a int, b serial)",
        "CREATE TYPE sl.e AS ENUM ('x')",
        "CREATE VIEW sl.v AS SELECT a FROM sl.t",
        "CREATE AGGREGATE sl.ag(int) (sfunc = int4pl, stype = int)",
        "CREATE DOMAIN sl.d AS int",
        "CREATE SEQUENCE sl.q2",
        "CREATE MATERIALIZED VIEW sl.mv AS SELECT 1 AS x",
        "CREATE STATISTICS sl.st ON a, b FROM sl.t",
        "CREATE COLLATION sl.c (provider = icu, locale = 'und')",
    ] {
        ok(&mut s, sql);
    }
    let lines = |f: &dyn Fn(&str, &str) -> String| -> String {
        MADE.iter()
            .map(|(k, o)| f(k, o))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        err_detail(&mut s, "DROP SCHEMA sl"),
        (
            "2BP01 cannot drop schema sl because other objects depend on it".into(),
            lines(&|k, o| format!("{k} {o} depends on schema sl"))
        )
    );
    assert_eq!(
        notices(&mut s, "DROP SCHEMA sl CASCADE"),
        [(
            "drop cascades to 10 other objects".into(),
            lines(&|k, o| format!("drop cascades to {k} {o}"))
        )]
    );
    let _ = child.kill();
}
