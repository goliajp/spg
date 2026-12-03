//! A number drawn before or around a sequence's rename is not handed out
//! again.
//!
//! A REPEATABLE READ or SERIALIZABLE transaction that began before another
//! connection renamed the sequence drew from its own copy under the old
//! name: the next row took the same number, and after a kill the committed
//! row was refused on replay and lost. In a PL/pgSQL body, what the
//! statement drew before a rename, or before a block that renamed or
//! dropped the sequence and failed, was dropped and drawn again. Expected
//! values are PostgreSQL 18.6's for the same statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn rows(s: &mut TcpStream, table: &str) -> String {
    one(
        s,
        &format!("SELECT string_agg(id || ':' || v, ',' ORDER BY v) FROM {table}"),
    )
}

#[test]
fn a_snapshot_transaction_draws_from_the_sequence_another_renamed() {
    for level in ["REPEATABLE READ", "SERIALIZABLE"] {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
        let mut b = connect(&addr);
        run(
            &mut a,
            &[
                "CREATE TABLE w (id serial PRIMARY KEY, v int)",
                "CREATE TABLE iw (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, v int)",
                "CREATE SEQUENCE dq",
                "CREATE TABLE dw (id int DEFAULT nextval('dq'), v int)",
                "INSERT INTO w (v) VALUES (1)",
                "INSERT INTO iw (v) VALUES (1)",
                "INSERT INTO dw (v) VALUES (1)",
                "CREATE TABLE o (x int)",
                &format!("BEGIN ISOLATION LEVEL {level}"),
                "SELECT count(*) FROM o",
            ],
        );
        run(
            &mut b,
            &[
                "ALTER SEQUENCE w_id_seq RENAME TO z",
                // the old name taken by another sequence
                "CREATE SEQUENCE w_id_seq START 1000",
                "ALTER SEQUENCE iw_id_seq RENAME TO iz",
                "ALTER SEQUENCE dq RENAME TO dz",
            ],
        );
        for t in ["w", "iw", "dw"] {
            let insert = format!("INSERT INTO {t} (v) VALUES (9) RETURNING id");
            assert_eq!(one(&mut b, &insert), "2", "{level} {t}");
            let insert = format!("INSERT INTO {t} (v) VALUES (8) RETURNING id");
            assert_eq!(one(&mut a, &insert), "3", "{level} {t}");
        }
        ok(&mut a, "COMMIT");
        for t in ["w", "iw", "dw"] {
            let insert = format!("INSERT INTO {t} (v) VALUES (50) RETURNING id");
            assert_eq!(one(&mut a, &insert), "4", "{level} {t}");
        }
        let mut child = child;
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut child, mut a) = start(&dir);
        for t in ["w", "iw", "dw"] {
            assert_eq!(rows(&mut a, t), "1:1,3:8,2:9,4:50", "{level} {t}");
            let insert = format!("INSERT INTO {t} (v) VALUES (60) RETURNING id");
            assert_eq!(one(&mut a, &insert), "5", "{level} {t}");
        }
        assert_eq!(one(&mut a, "SELECT nextval('w_id_seq')"), "1000", "{level}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn a_body_keeps_what_it_drew_before_a_rename() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE r (n text, a int, b int)",
            // a rename in an inner block that fails
            "CREATE SEQUENCE k",
            "SELECT nextval('k'), nextval('k')",
            "DO $$ DECLARE a int; b int; BEGIN a := nextval('k'); \
             BEGIN ALTER SEQUENCE k RENAME TO k2; RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN others THEN NULL; END; \
             b := nextval('k'); INSERT INTO r VALUES ('k', a, b); END $$",
            // a drop in an inner block that fails
            "CREATE SEQUENCE kd START 8",
            "DO $$ DECLARE a int; b int; BEGIN a := nextval('kd'); \
             BEGIN DROP SEQUENCE kd; RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN others THEN NULL; END; \
             b := nextval('kd'); INSERT INTO r VALUES ('kd', a, b); END $$",
            // draws inside the failing block are kept too
            "CREATE SEQUENCE q",
            "DO $$ DECLARE a int; BEGIN a := nextval('q'); \
             BEGIN PERFORM nextval('q'); ALTER SEQUENCE q RENAME TO q2; RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN others THEN NULL; END; \
             INSERT INTO r VALUES ('q', a, nextval('q')); END $$",
            // drawn in the block that drops or renames it and fails
            "CREATE SEQUENCE kx START 20",
            "DO $$ DECLARE a int; b int; BEGIN BEGIN a := nextval('kx'); DROP SEQUENCE kx; \
             RAISE EXCEPTION 'x'; EXCEPTION WHEN others THEN NULL; END; \
             b := nextval('kx'); INSERT INTO r VALUES ('kx', a, b); END $$",
            "CREATE SEQUENCE ky START 40",
            "BEGIN",
            "DO $$ DECLARE a int; b int; BEGIN BEGIN a := nextval('ky'); DROP SEQUENCE ky; \
             RAISE EXCEPTION 'x'; EXCEPTION WHEN others THEN NULL; END; \
             b := nextval('ky'); INSERT INTO r VALUES ('ky', a, b); END $$",
            "COMMIT",
            "CREATE SEQUENCE kz START 60",
            "DO $$ DECLARE a int; b int; BEGIN BEGIN a := nextval('kz'); \
             ALTER SEQUENCE kz RENAME TO kz2; PERFORM nextval('kz2'); \
             RAISE EXCEPTION 'x'; EXCEPTION WHEN others THEN NULL; END; \
             b := nextval('kz'); INSERT INTO r VALUES ('kz', a, b); END $$",
            // no failure: the draws go with the sequence
            "CREATE SEQUENCE b",
            "DO $$ BEGIN PERFORM nextval('b'); PERFORM nextval('b'); \
             ALTER SEQUENCE b RENAME TO b2; END $$",
            "CREATE SEQUENCE s",
            "CREATE TABLE t (id int DEFAULT nextval('s'), v int)",
            "DO $$ BEGIN INSERT INTO t VALUES (nextval('s'), 1); INSERT INTO t (v) VALUES (2); \
             ALTER SEQUENCE s RENAME TO s2; INSERT INTO t (v) VALUES (3); \
             INSERT INTO t VALUES (nextval('s2'), 4); END $$",
            // the sequence moves with its schema
            "CREATE SCHEMA sa",
            "CREATE SEQUENCE sa.m",
            "DO $$ BEGIN PERFORM nextval('sa.m'); PERFORM nextval('sa.m'); \
             ALTER SCHEMA sa RENAME TO sb; END $$",
        ],
    );
    let check = |s: &mut TcpStream| {
        assert_eq!(
            one(
                s,
                "SELECT string_agg(n || ':' || a || ':' || b, ',' ORDER BY n) FROM r"
            ),
            "k:3:4,kd:8:9,kx:20:21,ky:40:41,kz:60:62,q:1:3"
        );
        assert_eq!(rows(s, "t"), "1:1,2:2,3:3,4:4");
    };
    check(&mut s);
    assert_eq!(one(&mut s, "SELECT nextval('b2'), nextval('sb.m')"), "3|3");
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    check(&mut s);
    assert_eq!(
        one(
            &mut s,
            "SELECT nextval('k'), nextval('kd'), nextval('q'), nextval('b2'), nextval('s2'), \
             nextval('sb.m'), nextval('kx'), nextval('ky'), nextval('kz')"
        ),
        "5|10|4|4|5|4|22|42|63"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
