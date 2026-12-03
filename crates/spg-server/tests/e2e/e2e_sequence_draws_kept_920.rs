//! What was drawn from a sequence stays that sequence's.
//!
//! `currval` was kept by a number another connection's commit could take,
//! and a ROLLBACK matched sequences by name, so one made in the rolled back
//! transaction moved the one whose name it had taken. A PL/pgSQL block that
//! failed, a ROLLBACK in one, and ROLLBACK TO on a sequence the transaction
//! made handed serial values out again. Expected values are PostgreSQL
//! 18.6's for the same statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn answers(s: &mut TcpStream, pairs: &[(&str, &str)]) {
    for (sql, want) in pairs {
        assert_eq!(one(s, sql), *want, "{sql}");
    }
}

#[test]
fn what_a_session_drew_is_its_sequences_own() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut o = connect(&addr);
    // another connection takes the number the new sequence had
    run(
        &mut s,
        &[
            "BEGIN",
            "CREATE TABLE ta (id serial, v int)",
            "INSERT INTO ta (v) VALUES (1)",
        ],
    );
    ok(&mut o, "CREATE TABLE tb (id serial, v int)");
    ok(&mut s, "COMMIT");
    answers(
        &mut s,
        &[
            ("SELECT currval('ta_id_seq')", "1"),
            ("SELECT lastval()", "1"),
        ],
    );
    let undefined = |s: &mut TcpStream, seq: &str| {
        let e = err(s, &format!("SELECT currval('{seq}')"));
        let want = format!("currval of sequence \"{seq}\" is not yet defined in this session");
        assert!(e.ends_with(&want), "{e}");
    };
    undefined(&mut s, "tb_id_seq");
    // and while the transaction goes on
    run(
        &mut s,
        &[
            "BEGIN",
            "CREATE TABLE tc (id serial, v int)",
            "INSERT INTO tc (v) VALUES (1), (2), (3)",
        ],
    );
    ok(&mut o, "CREATE TABLE td (id serial, v int)");
    run(
        &mut s,
        &["SELECT * FROM tc", "ALTER SEQUENCE tc_id_seq RENAME TO tcs"],
    );
    assert_eq!(one(&mut s, "SELECT currval('tcs'), lastval()"), "3|3");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT currval('tcs'), lastval()"), "3|3");
    undefined(&mut s, "td_id_seq");
    // a frozen view takes nothing in before its COMMIT
    run(
        &mut s,
        &[
            "BEGIN ISOLATION LEVEL REPEATABLE READ",
            "CREATE TABLE te (id serial, v int)",
            "INSERT INTO te (v) VALUES (1), (2)",
        ],
    );
    ok(&mut o, "CREATE TABLE tf (id serial, v int)");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT currval('te_id_seq'), lastval()"), "2|2");
    undefined(&mut s, "tf_id_seq");
    // a sequence rolled back takes what was drawn from it along
    run(
        &mut s,
        &[
            "BEGIN",
            "CREATE SEQUENCE gone",
            "SELECT nextval('gone')",
            "ROLLBACK",
            "CREATE SEQUENCE next",
        ],
    );
    undefined(&mut s, "next");
    let e = err(&mut s, "SELECT lastval()");
    assert!(
        e.ends_with("lastval is not yet defined in this session"),
        "{e}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_rollback_moves_no_other_sequence() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SEQUENCE r",
            "SELECT nextval('r')",
            "CREATE TABLE sr (id serial, v int)",
            "INSERT INTO sr (v) VALUES (1)",
        ],
    );
    let insert = "INSERT INTO sr (v) VALUES (1) RETURNING id";
    for (taken, want) in [
        (
            [
                "ALTER SEQUENCE r RENAME TO r2",
                "CREATE SEQUENCE r START 70",
            ],
            "2",
        ),
        (["DROP SEQUENCE r", "CREATE SEQUENCE r START 1000"], "3"),
    ] {
        ok(&mut s, "BEGIN");
        run(&mut s, &taken);
        run(&mut s, &["SELECT nextval('r')", "ROLLBACK"]);
        assert_eq!(one(&mut s, "SELECT nextval('r')"), want, "{taken:?}");
    }
    run(
        &mut s,
        &[
            "BEGIN",
            "ALTER SEQUENCE sr_id_seq RENAME TO x",
            "CREATE SEQUENCE sr_id_seq START 70",
            "SELECT nextval('sr_id_seq')",
        ],
    );
    assert_eq!(one(&mut s, insert), "2");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, insert), "3");
    run(
        &mut s,
        &[
            "BEGIN",
            "SAVEPOINT a",
            "ALTER SEQUENCE r RENAME TO r2",
            "CREATE SEQUENCE r START 70",
            "SELECT nextval('r')",
        ],
    );
    assert_eq!(one(&mut s, "SELECT nextval('r2')"), "4");
    ok(&mut s, "ROLLBACK TO a");
    assert_eq!(one(&mut s, "SELECT nextval('r')"), "5");
    ok(&mut s, "COMMIT");
    // nor does a block that failed
    let block = |body: &str| {
        format!(
            "DO $$ BEGIN BEGIN {body} RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN OTHERS THEN NULL; END; END $$"
        )
    };
    for (body, want) in [
        (
            "EXECUTE 'ALTER SEQUENCE r RENAME TO r2'; PERFORM nextval('r2');",
            "7",
        ),
        (
            "EXECUTE 'DROP SEQUENCE r'; EXECUTE 'CREATE SEQUENCE r START 90'; \
             EXECUTE 'SELECT nextval(''r'')';",
            "8",
        ),
    ] {
        ok(&mut s, &block(body));
        assert_eq!(one(&mut s, "SELECT nextval('r')"), want, "{body}");
    }
    run(
        &mut s,
        &[
            "CREATE SEQUENCE dn INCREMENT -1",
            "CREATE TABLE down (id int DEFAULT nextval('dn'), v int)",
        ],
    );
    for want in ["-3", "-6"] {
        ok(&mut s, &block("INSERT INTO down (v) VALUES (1), (2);"));
        assert_eq!(one(&mut s, "SELECT nextval('dn')"), want);
    }
    let row = "INSERT INTO sr (v) VALUES (1);";
    ok(&mut s, &block(row));
    assert_eq!(one(&mut s, insert), "5");
    err(
        &mut s,
        &format!("DO $$ BEGIN {row} RAISE EXCEPTION 'x'; END $$"),
    );
    assert_eq!(one(&mut s, insert), "7");
    ok(&mut s, &format!("DO $$ BEGIN {row} ROLLBACK; {row} END $$"));
    assert_eq!(one(&mut s, "SELECT max(id) FROM sr"), "9");
    ok(
        &mut s,
        "CREATE FUNCTION f(i int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO sr (v) VALUES (i); IF i = 3 THEN RAISE EXCEPTION 'x'; END IF; \
         RETURN i; END $$",
    );
    err(&mut s, "SELECT f(g) FROM generate_series(1, 3) g");
    assert_eq!(one(&mut s, insert), "13");
    // a sequence the transaction made, under a block and a savepoint
    let new = "INSERT INTO nw (v) VALUES (1) RETURNING id";
    run(&mut s, &["BEGIN", "CREATE TABLE nw (id serial, v int)"]);
    ok(&mut s, &block("INSERT INTO nw (v) VALUES (1), (2);"));
    assert_eq!(one(&mut s, new), "3");
    run(
        &mut s,
        &[
            "SAVEPOINT a",
            "ALTER SEQUENCE nw_id_seq RENAME TO ns",
            "INSERT INTO nw (v) VALUES (1)",
            "ROLLBACK TO a",
        ],
    );
    assert_eq!(one(&mut s, "SELECT currval('nw_id_seq')"), "4");
    assert_eq!(one(&mut s, new), "5");
    ok(&mut s, "SAVEPOINT b");
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    ok(&mut connect(&addr), "CREATE TABLE other (id serial)");
    assert_eq!(one(&mut s, new), "6");
    ok(&mut s, "ROLLBACK TO b");
    assert_eq!(one(&mut s, "SELECT currval('nw_id_seq'), lastval()"), "6|6");
    assert_eq!(one(&mut s, new), "7");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT currval('nw_id_seq'), lastval()"), "7|7");
    child.kill().unwrap();
    child.wait().unwrap();
}
