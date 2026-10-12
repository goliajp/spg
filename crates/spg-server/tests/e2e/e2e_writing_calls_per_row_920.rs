//! 9.2.0 — a SELECT over a table may call a PL/pgSQL function that writes,
//! once for each row, as on PostgreSQL 18.6: each call sees what the ones
//! before it wrote, a filter that calls one runs first and decides which
//! rows the other calls see, a LIMIT with nothing to order stops the
//! calls, and a call that fails leaves none of the statement's writes.
//! SPG refused every such call with a FROM.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_writing_call_runs_once_per_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE k (id int)",
        "INSERT INTO k VALUES (1), (2), (3)",
        "CREATE TABLE log (v int)",
        "CREATE FUNCTION addk(x int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN INSERT INTO log VALUES (x * 10); RETURN x + 100; END $$",
        "CREATE FUNCTION cnt() RETURNS bigint LANGUAGE plpgsql \
         AS $$ BEGIN INSERT INTO log VALUES (0); RETURN (SELECT count(*) FROM log); END $$",
        "CREATE FUNCTION boom(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO log VALUES (x); IF x = 3 THEN RAISE EXCEPTION 'boom %', x; END IF; RETURN x; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT addk(id) FROM k ORDER BY id", "101\n102\n103\n"),
        ("SELECT * FROM log ORDER BY v", "10\n20\n30\n"),
        (
            "SELECT id, addk(id) FROM k WHERE id > 1 ORDER BY id",
            "2|102\n3|103\n",
        ),
        ("SELECT count(*) FROM log", "5\n"),
        ("SELECT sum(addk(id)) FROM k", "306\n"),
        ("SELECT count(*) FROM log", "8\n"),
        ("SELECT cnt() FROM k ORDER BY 1", "9\n10\n11\n"),
        ("SELECT addk(id) FROM k LIMIT 1", "101\n"),
        ("SELECT addk(id) FROM k WHERE id > 5", ""),
        (
            "SELECT q.id, addk(q.id) + 1 AS r FROM k AS q WHERE q.id = 2",
            "2|103\n",
        ),
        ("SELECT count(*) FROM log", "13\n"),
        (
            "SELECT id FROM k WHERE addk(id) > 101 ORDER BY id",
            "2\n3\n",
        ),
        ("SELECT count(*) FROM log", "16\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    let msgs = query(&mut s, "SELECT boom(id) FROM k ORDER BY id");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&e.body, b'M').as_deref(), Some("boom 3"));
    assert_eq!(rows(&mut s, "SELECT count(*) FROM log"), "16\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
