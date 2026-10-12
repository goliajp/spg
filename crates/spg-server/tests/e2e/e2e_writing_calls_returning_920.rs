//! 9.2.0 — a RETURNING list that calls a function whose body writes runs
//! the call once for each returned row, as on PostgreSQL 18.6; SPG
//! refused it. A call that fails takes the statement back with it.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn returning_calls_a_writing_function_per_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE k (id int, v text)",
        "CREATE TABLE log (id int)",
        "INSERT INTO k VALUES (1, 'a'), (2, 'b'), (3, 'c')",
        "CREATE FUNCTION addk(x int) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO log VALUES (x); RETURN x * 100; END $$",
        "CREATE FUNCTION boom(x int) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO log VALUES (x); IF x = 2 THEN RAISE EXCEPTION 'b2'; END IF; \
         RETURN x; END $$",
    ] {
        ok(&mut s, sql);
    }
    let count = |s: &mut std::net::TcpStream| rows(s, "SELECT count(*) FROM log");
    for (sql, want, tag, logged) in [
        (
            "UPDATE k SET v = v || '!' WHERE id < 3 RETURNING id, addk(id)",
            "1|100\n2|200\n",
            "UPDATE 2",
            "2\n",
        ),
        (
            "DELETE FROM k WHERE id = 3 RETURNING addk(id)",
            "300\n",
            "DELETE 1",
            "3\n",
        ),
        (
            "INSERT INTO k VALUES (9, 'z') RETURNING addk(id)",
            "900\n",
            "INSERT 0 1",
            "4\n",
        ),
        (
            "UPDATE k SET v = 'z' WHERE id > 100 RETURNING id, addk(id)",
            "",
            "UPDATE 0",
            "4\n",
        ),
        (
            "DELETE FROM k WHERE id = 1 RETURNING k.id AS kid, addk(k.id) + 1 AS r, v",
            "1|101|a!\n",
            "DELETE 1",
            "5\n",
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(
            (r.rows.as_str(), r.tag.as_deref()),
            (want, Some(tag)),
            "{sql}"
        );
        assert_eq!(count(&mut s), logged, "{sql}");
    }
    let r = run(&mut s, "UPDATE k SET v = 'q' RETURNING boom(id)", "");
    assert_eq!(r.error.as_deref(), Some("P0001: b2"));
    assert_eq!(count(&mut s), "5\n");
    assert_eq!(rows(&mut s, "SELECT * FROM k ORDER BY id"), "2|b!\n9|z\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
