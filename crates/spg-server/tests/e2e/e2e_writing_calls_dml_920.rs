//! 9.2.0 — an UPDATE or DELETE of one table may call a PL/pgSQL function
//! that writes, once per row, as on PostgreSQL 18.6: a WHERE's call for
//! every row scanned, a SET's for each row kept, a RETURNING with no row
//! answering its columns, and a call that fails leaving none of the
//! statement's writes. SPG refused each such call.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_write_runs_a_writing_call_per_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE k (id int, v text)",
        "INSERT INTO k VALUES (1, 'a'), (2, 'b'), (3, 'c')",
        "CREATE TABLE log (v int)",
        "CREATE FUNCTION addk(x int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN INSERT INTO log VALUES (x * 10); RETURN x + 100; END $$",
        "CREATE FUNCTION boom(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO log VALUES (x); IF x = 3 THEN RAISE EXCEPTION 'boom %', x; END IF; RETURN x; END $$",
    ] {
        ok(&mut s, sql);
    }
    let r = run(&mut s, "UPDATE k SET id = addk(id) WHERE id = 1", "");
    assert_eq!(r.tag.as_deref(), Some("UPDATE 1"));
    assert_eq!(
        rows(&mut s, "SELECT * FROM k ORDER BY id"),
        "2|b\n3|c\n101|a\n"
    );
    for (sql, want) in [
        (
            "UPDATE k SET v = v || addk(id)::text WHERE id > 1 RETURNING id, v",
            "2|b102\n3|c103\n101|a201\n",
        ),
        (
            "DELETE FROM k WHERE addk(id) > 102 RETURNING id",
            "3\n101\n",
        ),
        ("SELECT * FROM k ORDER BY id", "2|b102\n"),
        ("SELECT count(*) FROM log", "7\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    let msgs = query(&mut s, "UPDATE k SET v = 'z' || boom(id + 1) WHERE true");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&e.body, b'M').as_deref(), Some("boom 3"));
    assert_eq!(rows(&mut s, "SELECT * FROM k ORDER BY id"), "2|b102\n");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM log"), "7\n");
    let sql = "UPDATE k SET v = addk(id)::text WHERE id > 1000 RETURNING id";
    let msgs = query(&mut s, sql);
    assert!(
        msgs.iter().any(|m| m.ty == b'T'),
        "{sql}: no RowDescription"
    );
    assert!(!msgs.iter().any(|m| m.ty == b'D'), "{sql}");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM log"), "7\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
