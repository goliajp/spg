//! 9.2.0 — DROP TABLE of several tables, and of one with inheritance
//! children or partitions: each table was dropped or refused on its own,
//! CASCADE did not take inheritance children, and a view over a partition
//! was left without its table. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const THREE: &[&str] = &[
    "CREATE TABLE a (x int)",
    "CREATE TABLE b () INHERITS (a)",
    "CREATE TABLE c () INHERITS (b)",
];

fn make(s: &mut TcpStream, sql: &[&str]) {
    sql.iter().for_each(|q| drop(ok(s, q)));
}

#[test]
fn what_holds_a_drop_back() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let two_views: &[&str] = &[
        "CREATE TABLE a (x int)",
        "CREATE VIEW v1 AS SELECT * FROM a",
        "CREATE TABLE b (x int)",
        "CREATE VIEW v2 AS SELECT a.x FROM a JOIN b USING (x)",
    ];
    let partition: &[&str] = &[
        "CREATE TABLE p (k int) PARTITION BY LIST (k)",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES IN (1)",
        "CREATE VIEW pv AS SELECT * FROM p1",
    ];
    let keyed: &[&str] = &[
        "CREATE TABLE t1 (id int PRIMARY KEY)",
        "CREATE TABLE t2 (r int REFERENCES t1)",
    ];
    for (setup, sql, want) in [
        (
            THREE,
            "DROP TABLE a",
            "cannot drop table a because other objects depend on it\nDETAIL:  table b depends on table a\ntable c depends on table b",
        ),
        (
            THREE,
            "DROP TABLE a, b",
            "cannot drop desired object(s) because other objects depend on them\nDETAIL:  table c depends on table b",
        ),
        (
            THREE,
            "DROP TABLE a, c",
            "cannot drop desired object(s) because other objects depend on them\nDETAIL:  table b depends on table a",
        ),
        (
            THREE,
            "DROP TABLE c, b, b, a, a, nosuch",
            "table \"nosuch\" does not exist",
        ),
        (
            &["CREATE TABLE a (x int)", "CREATE TABLE b () INHERITS (a)"],
            "DROP TABLE a, a",
            "cannot drop desired object(s) because other objects depend on them\nDETAIL:  table b depends on table a",
        ),
        (
            &[
                "CREATE TABLE a (x int)",
                "CREATE TABLE b () INHERITS (a)",
                "CREATE TABLE m () INHERITS (a, b)",
            ],
            "DROP TABLE a",
            "cannot drop table a because other objects depend on it\nDETAIL:  table b depends on table a\ntable m depends on table a",
        ),
        (
            THREE,
            "DROP TABLE a, nosuch",
            "table \"nosuch\" does not exist",
        ),
        (
            two_views,
            "DROP TABLE a, b",
            "cannot drop desired object(s) because other objects depend on them\nDETAIL:  view v1 depends on table a\nview v2 depends on table a",
        ),
        (
            partition,
            "DROP TABLE p",
            "cannot drop table p because other objects depend on it\nDETAIL:  view pv depends on table p1",
        ),
        (
            partition,
            "DROP TABLE p1",
            "cannot drop table p1 because other objects depend on it\nDETAIL:  view pv depends on table p1",
        ),
        (
            keyed,
            "DROP TABLE t1",
            "cannot drop table t1 because other objects depend on it\nDETAIL:  constraint t2_r_fkey on table t2 depends on table t1",
        ),
        (
            &["CREATE TABLE a (x int)", "CREATE TABLE g (c a)"],
            "DROP TABLE a",
            "cannot drop table a because other objects depend on it\nDETAIL:  column c of table g depends on type a",
        ),
    ] {
        ok(&mut s, "BEGIN");
        make(&mut s, setup);
        let (message, detail) = err_detail(&mut s, sql);
        let message = message.split_once(' ').unwrap().1.to_string();
        let detail = if detail.is_empty() {
            message
        } else {
            format!("{message}\nDETAIL:  {detail}")
        };
        assert_eq!(detail, want, "{sql}");
        ok(&mut s, "ROLLBACK");
    }
    for (setup, sql, want) in [
        (THREE, "DROP TABLE c, b, a", ""),
        (THREE, "DROP TABLE a, b, c", ""),
        (
            THREE,
            "DROP TABLE a CASCADE",
            "drop cascades to 2 other objects: drop cascades to table b\ndrop cascades to table c",
        ),
        (
            THREE,
            "DROP TABLE b, a, b CASCADE",
            "drop cascades to table c",
        ),
        (
            &[
                "CREATE TABLE a (x int)",
                "CREATE TABLE b () INHERITS (a)",
                "CREATE VIEW v AS SELECT * FROM b",
                "CREATE TABLE d (y int) INHERITS (a)",
            ],
            "DROP TABLE a CASCADE",
            "drop cascades to 3 other objects: drop cascades to table b\ndrop cascades to view v\ndrop cascades to table d",
        ),
        (
            &[
                "CREATE TABLE a (x int)",
                "CREATE TABLE b () INHERITS (a)",
                "CREATE TABLE m () INHERITS (a, b)",
            ],
            "DROP TABLE b CASCADE",
            "drop cascades to table m",
        ),
        (
            &[
                "CREATE TABLE a (x int)",
                "CREATE TABLE b () INHERITS (a)",
                "CREATE VIEW v AS SELECT * FROM a",
                "CREATE TABLE d () INHERITS (a)",
            ],
            "DROP TABLE a CASCADE",
            "drop cascades to 3 other objects: drop cascades to table b\ndrop cascades to view v\ndrop cascades to table d",
        ),
        (
            &[
                "CREATE TABLE a (x int)",
                "CREATE TABLE b () INHERITS (a)",
                "CREATE TABLE m () INHERITS (a, b)",
            ],
            "DROP TABLE a CASCADE",
            "drop cascades to 2 other objects: drop cascades to table b\ndrop cascades to table m",
        ),
        (
            partition,
            "DROP TABLE p CASCADE",
            "drop cascades to view pv",
        ),
        (keyed, "DROP TABLE t1, t2", ""),
        (
            keyed,
            "DROP TABLE t1 CASCADE",
            "drop cascades to constraint t2_r_fkey on table t2",
        ),
        (
            two_views,
            "DROP TABLE IF EXISTS a, nosuch CASCADE",
            "table \"nosuch\" does not exist, skipping; drop cascades to 2 other objects: drop cascades to view v1\ndrop cascades to view v2",
        ),
        (
            &["CREATE TABLE a (x int)", "CREATE TABLE g (c a)"],
            "DROP TABLE a, g",
            "",
        ),
    ] {
        ok(&mut s, "BEGIN");
        make(&mut s, setup);
        let told: Vec<String> = notices(&mut s, sql)
            .into_iter()
            .map(|(m, d)| if d.is_empty() { m } else { format!("{m}: {d}") })
            .collect();
        assert_eq!(told.join("; "), want, "{sql}");
        ok(&mut s, "ROLLBACK");
    }
}

#[test]
fn what_goes_is_gone_after_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    make(&mut s, THREE);
    make(
        &mut s,
        &[
            "CREATE TABLE p (k int) PARTITION BY LIST (k)",
            "CREATE TABLE p1 PARTITION OF p FOR VALUES IN (1)",
            "CREATE TABLE ps (id serial) INHERITS (a)",
            "INSERT INTO ps DEFAULT VALUES",
            "CREATE TABLE kept (x int)",
            "CREATE VIEW v AS SELECT * FROM b",
            "CREATE MATERIALIZED VIEW mv AS SELECT * FROM v",
            "DROP TABLE a, p CASCADE",
        ],
    );
    let left = "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
                WHERE relnamespace = 'public'::regnamespace";
    let child = across_restarts(&dir, child, |s| assert_eq!(one(s, left), "kept"));
    let _guard = crate::common::ChildGuard(child);
}
