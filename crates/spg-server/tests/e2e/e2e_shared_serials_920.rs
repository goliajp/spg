//! 9.2.0 — an inheritance child and a partition number a serial column
//! from their parent's sequence.
//!
//! Each counted on its own: a child's first row took 1 whatever the parent
//! had handed out, so ids repeated across the hierarchy, and every child
//! showed a `<child>_id_seq` in its default, in `pg_class` and in a dump.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn children_and_partitions_share_the_parents_serial() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (id serial PRIMARY KEY, v int)",
        "CREATE TABLE kid (x int) INHERITS (p)",
        "CREATE TABLE gk (y int) INHERITS (kid)",
        "INSERT INTO p (v) VALUES (1)",
        "INSERT INTO kid (v) VALUES (2)",
        "INSERT INTO gk (v) VALUES (3)",
        "INSERT INTO p (v) VALUES (4)",
        "CREATE TABLE pt (id serial, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt (k) VALUES (1)",
        "INSERT INTO pt (k) VALUES (15)",
        "INSERT INTO pt1 (k) VALUES (3)",
        "INSERT INTO pt2 (k) VALUES (16)",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(s, "SELECT id, v FROM p ORDER BY v"),
            ["1|1", "2|2", "3|3", "4|4"]
        );
        assert_eq!(
            ok(s, "SELECT id, k FROM pt ORDER BY k"),
            ["1|1", "3|3", "2|15", "4|16"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT table_name, column_default FROM information_schema.columns \
                 WHERE column_name = 'id' AND table_name IN ('kid', 'gk', 'pt1', 'pt2') \
                 ORDER BY table_name"
            ),
            [
                "gk|nextval('p_id_seq'::regclass)",
                "kid|nextval('p_id_seq'::regclass)",
                "pt1|nextval('pt_id_seq'::regclass)",
                "pt2|nextval('pt_id_seq'::regclass)",
            ]
        );
        assert_eq!(
            ok(
                s,
                "SELECT relname FROM pg_class WHERE relkind = 'S' ORDER BY 1"
            ),
            ["p_id_seq", "pt_id_seq"]
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Rows inserted through a partitioned table take their serial values in
/// the order the statement lists them, before they are routed.
#[test]
fn rows_through_a_partitioned_table_are_numbered_in_statement_order() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE pt (id serial, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt (k) VALUES (1), (15), (2)",
        "INSERT INTO pt VALUES (DEFAULT, 3), (100, 4), (DEFAULT, 16)",
        "INSERT INTO pt (k, id) VALUES (5, DEFAULT), (17, 50)",
        "INSERT INTO pt1 (k) VALUES (6)",
        "INSERT INTO pt VALUES (DEFAULT, 19), (DEFAULT, 7)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT id, k FROM pt ORDER BY k"),
        [
            "1|1", "3|2", "4|3", "100|4", "6|5", "7|6", "9|7", "2|15", "5|16", "50|17", "8|19"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "INSERT INTO pt (k) VALUES (8), (18) RETURNING id, k"
        ),
        ["10|8", "11|18"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
