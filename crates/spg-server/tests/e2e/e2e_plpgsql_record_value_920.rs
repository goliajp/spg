//! 9.2.0 — a `record` variable a SELECT INTO or a FOR loop bound holds
//! the whole row, as on PostgreSQL 18.6: `RAISE NOTICE '%', r` prints
//! `(1,x)`, `RETURN r` returns it, it compares with a ROW, and with no
//! row it is a row of NULLs that IS NULL. SPG held only the first column.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_record_variable_holds_the_whole_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE FUNCTION rr() RETURNS record LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN SELECT * INTO r FROM t WHERE a = 2; RETURN r; END $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT rr()"), "(2,y)\n");
    for (body, said) in [
        (
            "SELECT * INTO r FROM t WHERE a = 9; RAISE NOTICE '[%] %', r, r IS NULL",
            &["[(,)] t"][..],
        ),
        (
            "SELECT a INTO r FROM t WHERE a = 1; RAISE NOTICE '[%]', r",
            &["[(1)]"],
        ),
        (
            "SELECT * INTO r FROM t WHERE a = 1; RAISE NOTICE '%', r = ROW(1, 'x'::text)",
            &["t"],
        ),
        (
            "SELECT * INTO r FROM t WHERE a = 1; RAISE NOTICE '%', r IS NULL",
            &["f"],
        ),
        (
            "SELECT * INTO STRICT r FROM t WHERE a = 1; RAISE NOTICE '%', r",
            &["(1,x)"],
        ),
        (
            "FOR r IN SELECT a, b FROM t ORDER BY a LOOP RAISE NOTICE '% %', r, r.b; END LOOP",
            &["(1,x) x", "(2,y) y"],
        ),
        (
            "SELECT * INTO r FROM t WHERE a = 2; v := r; RAISE NOTICE '%', v",
            &["(2,y)"],
        ),
        (
            "SELECT * INTO r FROM t WHERE a = 2; RAISE NOTICE '%', format('%s', r)",
            &["(2,y)"],
        ),
    ] {
        let sql = format!("DO $$ DECLARE r record; v text; BEGIN {body}; END $$");
        let r = run(&mut s, &sql, "");
        assert_eq!(r.error, None, "{body}");
        assert_eq!(r.notices, said, "{body}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
