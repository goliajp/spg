//! 9.2.0 — a PL/pgSQL variable declared as a table (`r t` or
//! `r t%ROWTYPE`) holds a row of that table's columns, as on PostgreSQL
//! 18.6: its fields read NULL before a row is assigned, a field the table
//! lacks is refused (42703), and the variable is the row itself. SPG read
//! `r.a` as a table reference and `t%ROWTYPE` as an untyped variable.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_variable_holds_a_tables_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int, b text)");
    ok(&mut s, "INSERT INTO t VALUES (1, 'x')");
    for (sql, want) in [
        (
            "DO $$ DECLARE r t; BEGIN RAISE NOTICE '[%]', r.a; END $$",
            &["[<NULL>]"][..],
        ),
        (
            "DO $$ DECLARE r t; BEGIN SELECT * INTO r FROM t; RAISE NOTICE '% %', r.a, r.b; END $$",
            &["1 x"][..],
        ),
        (
            "DO $$ DECLARE r t%ROWTYPE; BEGIN SELECT * INTO r FROM t; RAISE NOTICE '%', r; END $$",
            &["(1,x)"][..],
        ),
        (
            "DO $$ BEGIN DECLARE r t; BEGIN SELECT * INTO r FROM t WHERE a = 1; \
             RAISE NOTICE '%', r; END; END $$",
            &["(1,x)"][..],
        ),
        (
            "DO $$ DECLARE r t; BEGIN r.a := 5; r.b := 'y'; INSERT INTO t VALUES (r.a, r.b); END $$",
            &[][..],
        ),
        (
            "DO $$ DECLARE r t; BEGIN FOR r IN SELECT * FROM t ORDER BY a LOOP \
             RAISE NOTICE '%', r; END LOOP; END $$",
            &["(1,x)", "(5,y)"][..],
        ),
        (
            "DO $$ DECLARE r t; BEGIN r := ROW(7, 'z'); RAISE NOTICE '% %', r.b, r; END $$",
            &["z (7,z)"][..],
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, want, "{sql}");
    }
    assert_eq!(rows(&mut s, "SELECT * FROM t ORDER BY a"), "1|x\n5|y\n");
    ok(
        &mut s,
        "CREATE FUNCTION gt() RETURNS t LANGUAGE plpgsql AS \
         $$ DECLARE r t; BEGIN SELECT * INTO r FROM t WHERE a = 5; RETURN r; END $$",
    );
    assert_eq!(rows(&mut s, "SELECT gt(), (gt()).b"), "(5,y)|y\n");
    for (sql, code, msg) in [
        (
            "DO $$ DECLARE r t; BEGIN RAISE NOTICE '%', r.zz; END $$",
            "42703",
            "record \"r\" has no field \"zz\"",
        ),
        (
            "DO $$ DECLARE r t := '(3,c)'; BEGIN NULL; END $$",
            "42804",
            "cannot assign non-composite value to a record variable",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
