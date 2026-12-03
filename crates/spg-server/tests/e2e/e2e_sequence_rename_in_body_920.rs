//! A PL/pgSQL body that renames a sequence it draws from.
//!
//! In an explicit transaction, a body that drew, renamed the sequence and
//! drew again under the new name left the commit with the sequence where it
//! stood at the rename, when the new name sorted before the old one: the
//! next call handed the last number out again. After the rename, the old
//! name still drew in an assignment, where PostgreSQL finds no relation of
//! that name. Expected values are PostgreSQL 18.6's for the same statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn restart(child: std::process::Child, dir: &std::path::Path) -> (std::process::Child, TcpStream) {
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
    start(dir)
}

#[test]
fn a_body_that_renames_and_draws_again_hands_no_number_out_twice() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE r (n text, v bigint)");
    let opens = [
        None,
        Some("BEGIN"),
        Some("BEGIN ISOLATION LEVEL REPEATABLE READ"),
    ];
    let mut renamed = Vec::new();
    for (i, open) in opens.iter().enumerate() {
        // the new name sorting before the old one, then after it
        for new in [format!("a{i}"), format!("z{i}")] {
            let old = format!("m{i}{new}");
            ok(&mut s, &format!("CREATE SEQUENCE {old}"));
            if let Some(open) = open {
                ok(&mut s, open);
                ok(&mut s, "SELECT count(*) FROM r");
            }
            ok(
                &mut s,
                &format!(
                    "DO $$ BEGIN PERFORM nextval('{old}'); PERFORM nextval('{old}'); \
                     ALTER SEQUENCE {old} RENAME TO {new}; \
                     INSERT INTO r VALUES ('{new}', nextval('{new}')); END $$"
                ),
            );
            if open.is_some() {
                ok(&mut s, "COMMIT");
            }
            let next = format!("SELECT nextval('{new}')");
            assert_eq!(one(&mut s, &next), "4", "{open:?} {new}");
            renamed.push(new);
        }
    }
    run(
        &mut s,
        &[
            // the schema renamed to a name sorting before the old one
            "CREATE SCHEMA sz",
            "CREATE SEQUENCE sz.m",
            "BEGIN",
            "DO $$ BEGIN PERFORM nextval('sz.m'); PERFORM nextval('sz.m'); \
             ALTER SCHEMA sz RENAME TO sa; INSERT INTO r VALUES ('sa.m', nextval('sa.m')); END $$",
            "COMMIT",
        ],
    );
    assert_eq!(one(&mut s, "SELECT nextval('sa.m')"), "4");
    let all = "SELECT string_agg(n || ':' || v, ',' ORDER BY n) FROM r";
    let want = "a0:3,a1:3,a2:3,sa.m:3,z0:3,z1:3,z2:3";
    assert_eq!(one(&mut s, all), want);
    let (mut child, mut s) = restart(child, &dir);
    assert_eq!(one(&mut s, all), want);
    for new in &renamed {
        assert_eq!(
            one(&mut s, &format!("SELECT nextval('{new}')")),
            "5",
            "{new}"
        );
    }
    assert_eq!(one(&mut s, "SELECT nextval('sa.m')"), "5");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn the_old_name_after_a_rename_in_a_body_names_nothing() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE r (n text, v bigint)",
            "CREATE SEQUENCE k",
            "CREATE SEQUENCE kk",
            "CREATE SEQUENCE kp",
            "CREATE SEQUENCE kt",
            "CREATE SEQUENCE kq",
            "CREATE SEQUENCE rb",
            "CREATE SEQUENCE rt",
        ],
    );
    let gone = |name: &str| format!("42P01 relation \"{name}\" does not exist");
    let e = err(
        &mut s,
        "DO $$ DECLARE x bigint; BEGIN ALTER SEQUENCE k RENAME TO k2; x := nextval('k'); END $$",
    );
    assert_eq!(e, gone("k"));
    let e = err(
        &mut s,
        "DO $$ DECLARE x bigint; BEGIN x := nextval('kk'); ALTER SEQUENCE kk RENAME TO kj; \
         x := nextval('kk'); END $$",
    );
    assert_eq!(e, gone("kk"));
    let e = err(
        &mut s,
        "DO $$ BEGIN PERFORM nextval('kp'); ALTER SEQUENCE kp RENAME TO ka; \
         PERFORM nextval('kp'); END $$",
    );
    assert_eq!(e, gone("kp"));
    ok(&mut s, "BEGIN");
    let e = err(
        &mut s,
        "DO $$ DECLARE x bigint; BEGIN x := nextval('kt'); ALTER SEQUENCE kt RENAME TO ks; \
         x := nextval('kt'); END $$",
    );
    assert_eq!(e, gone("kt"));
    ok(&mut s, "ROLLBACK");
    let e = err(
        &mut s,
        "DO $$ DECLARE x bigint; BEGIN x := nextval('kq'); ALTER SEQUENCE kq RENAME TO kr; \
         x := currval('kq'); END $$",
    );
    assert_eq!(e, gone("kq"));
    // renamed away and back, the name draws again
    run(
        &mut s,
        &[
            "DO $$ DECLARE x bigint; y bigint; BEGIN x := nextval('rb'); \
             ALTER SEQUENCE rb RENAME TO rc; ALTER SEQUENCE rc RENAME TO rb; \
             y := nextval('rb'); INSERT INTO r VALUES ('rb', x * 10 + y); END $$",
            "BEGIN",
            "DO $$ DECLARE x bigint; y bigint; BEGIN x := nextval('rt'); \
             ALTER SEQUENCE rt RENAME TO ra; ALTER SEQUENCE ra RENAME TO rt; \
             y := nextval('rt'); INSERT INTO r VALUES ('rt', x * 10 + y); END $$",
            "COMMIT",
        ],
    );
    let check = |s: &mut TcpStream| {
        for name in ["k2", "kj", "ka", "ks", "kr", "rc", "ra"] {
            assert_eq!(err(s, &format!("SELECT nextval('{name}')")), gone(name));
        }
        let all = "SELECT string_agg(n || ':' || v, ',' ORDER BY n) FROM r";
        assert_eq!(one(s, all), "rb:12,rt:12");
    };
    check(&mut s);
    assert_eq!(
        one(
            &mut s,
            "SELECT nextval('k'), nextval('kk'), nextval('kp'), nextval('kt'), \
             nextval('kq'), nextval('rb'), nextval('rt')"
        ),
        "1|2|2|2|2|3|3"
    );
    let (mut child, mut s) = restart(child, &dir);
    check(&mut s);
    assert_eq!(
        one(
            &mut s,
            "SELECT nextval('k'), nextval('kk'), nextval('kp'), nextval('kt'), \
             nextval('kq'), nextval('rb'), nextval('rt')"
        ),
        "2|3|3|3|3|4|4"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_failed_block_in_a_transaction_keeps_what_it_drew() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE o (x int)",
            "CREATE SEQUENCE f",
            "CREATE SEQUENCE g",
            "CREATE SEQUENCE h",
            "BEGIN",
            "DO $$ BEGIN BEGIN ALTER SEQUENCE f RENAME TO f2; PERFORM nextval('f2'); \
             RAISE EXCEPTION 'x'; EXCEPTION WHEN others THEN NULL; END; END $$",
        ],
    );
    assert_eq!(one(&mut s, "SELECT nextval('f')"), "2");
    run(
        &mut s,
        &[
            "COMMIT",
            "BEGIN ISOLATION LEVEL REPEATABLE READ",
            "SELECT count(*) FROM o",
            "DO $$ BEGIN BEGIN ALTER SEQUENCE g RENAME TO g2; PERFORM nextval('g2'); \
             PERFORM nextval('g2'); RAISE EXCEPTION 'x'; EXCEPTION WHEN others THEN NULL; \
             END; END $$",
            "COMMIT",
            "BEGIN",
            "DO $$ DECLARE x bigint; BEGIN BEGIN x := nextval('h'); PERFORM nextval('h'); \
             RAISE EXCEPTION 'x'; EXCEPTION WHEN others THEN NULL; END; END $$",
            "COMMIT",
        ],
    );
    let all = "SELECT nextval('f'), nextval('g'), nextval('h')";
    assert_eq!(one(&mut s, all), "3|3|3");
    let (mut child, mut s) = restart(child, &dir);
    assert_eq!(one(&mut s, all), "4|4|4");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_sequence_cannot_take_an_index_or_a_composite_type_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE it (x int)",
            "CREATE INDEX ix ON it (x)",
            "CREATE TYPE ct AS (a int)",
            "CREATE SEQUENCE nm",
        ],
    );
    for name in ["ix", "ct", "it"] {
        let taken = format!("42P07 relation \"{name}\" already exists");
        let rename = format!("ALTER SEQUENCE nm RENAME TO {name}");
        assert_eq!(err(&mut s, &rename), taken);
    }
    let taken = "42P07 relation \"ct\" already exists";
    assert_eq!(err(&mut s, "CREATE SEQUENCE ct"), taken);
    assert_eq!(one(&mut s, "SELECT nextval('nm')"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
