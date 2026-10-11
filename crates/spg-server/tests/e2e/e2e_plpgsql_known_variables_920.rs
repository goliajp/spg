//! 9.2.0 — CREATE FUNCTION refuses a PL/pgSQL body that assigns to a name
//! no scope around the assignment declares, `x := 1` or `SELECT … INTO
//! x`, pointing at that assignment, as PostgreSQL 18.6 does (42601).
//! Parameters, a FOR loop's variable and FOUND are known. SPG made such a
//! function.

use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_assignment_names_a_known_variable() {
    let dir = unique_dir();
    let (mut child, mut s) = crate::e2e_drop_column_920::start(&dir);
    for (sql, at) in [
        (
            "CREATE FUNCTION u2() RETURNS int LANGUAGE plpgsql AS $$ BEGIN x := 1; RETURN 1; END $$",
            "x :=",
        ),
        (
            "CREATE FUNCTION u4() RETURNS int LANGUAGE plpgsql AS $$ \
             BEGIN SELECT 1 INTO y; RETURN 1; END $$",
            "y;",
        ),
        (
            "CREATE FUNCTION u6() RETURNS int LANGUAGE plpgsql AS $$ \
             BEGIN DECLARE q int; BEGIN q := 1; END; q := 2; RETURN 1; END $$",
            "q := 2",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"), "{sql}");
        let name = &at[..1];
        let msg = format!("\"{name}\" is not a known variable");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg.as_str()), "{sql}");
        let want = sql[..sql.find(at).unwrap()].chars().count() + 1;
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
    for sql in [
        "CREATE FUNCTION u1(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN a := a + 1; RETURN a; END $$",
        "CREATE FUNCTION u3() RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN FOR i IN 1..3 LOOP i := i; END LOOP; RETURN 1; END $$",
        "CREATE FUNCTION u7(OUT o int) LANGUAGE plpgsql AS $$ BEGIN o := 1; END $$",
        "CREATE FUNCTION u8() RETURNS int LANGUAGE plpgsql AS $$ BEGIN found := true; RETURN 1; END $$",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
