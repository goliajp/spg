//! 9.2.0 — a PL/pgSQL function with OUT parameters returns them when its
//! body ends or RETURNs nothing: one as its value, more as a row of them
//! by name, an INOUT one starting from its argument, as PostgreSQL 18.6
//! does. A RETURN with a value in such a function is refused at CREATE
//! with 42804. SPG answered `control reached end of function without
//! RETURN`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn out_parameters_are_the_result() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tt (v int)",
        "CREATE FUNCTION u7(OUT o int) LANGUAGE plpgsql AS $$ BEGIN o := 1; END $$",
        "CREATE FUNCTION u8(a int, OUT o int, OUT p text) LANGUAGE plpgsql AS $$ \
         BEGIN o := a + 1; p := 2.5; END $$",
        "CREATE FUNCTION u9(INOUT x int) LANGUAGE plpgsql AS $$ BEGIN x := x * 10; END $$",
        "CREATE FUNCTION u10(a int, OUT o int) LANGUAGE plpgsql AS $$ \
         BEGIN o := a; IF a > 0 THEN RETURN; END IF; o := -1; END $$",
        "CREATE FUNCTION u11(OUT o int) LANGUAGE plpgsql AS $$ BEGIN END $$",
        "CREATE FUNCTION u14(a int, OUT n bigint) LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO tt VALUES (a); SELECT count(*) INTO n FROM tt; END $$",
        "CREATE FUNCTION u17(OUT o int, OUT p text) LANGUAGE plpgsql AS $$ \
         BEGIN o := 2.6; p := 5; END $$",
        "CREATE FUNCTION u16(a int, OUT o numeric(5,2), OUT p int) LANGUAGE plpgsql AS $$ \
         BEGIN o := 1.234; p := a; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT u7()", "1"),
        ("SELECT u8(1)", "(2,2.5)"),
        ("SELECT (u8(1)).p", "2.5"),
        ("SELECT u9(4)", "40"),
        ("SELECT u10(5)::text || ',' || u10(-5)::text", "5,-1"),
        ("SELECT u11() IS NULL", "t"),
        ("SELECT u14(3)", "1"),
        ("SELECT u16(7)", "(1.234,7)"),
        ("SELECT u17()", "(3,5)"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "CREATE FUNCTION u13(OUT o int) RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN o := 1; RETURN 5; END $$",
        "CREATE FUNCTION u15(OUT o int) LANGUAGE plpgsql AS $$ BEGIN o := 1; RETURN NULL; END $$",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42804"), "{sql}");
        let msg = "RETURN cannot have a parameter in function with OUT parameters";
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        // PG points at the value RETURN was given
        let want = sql.rfind("RETURN ").unwrap() + "RETURN ".len() + 1;
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
