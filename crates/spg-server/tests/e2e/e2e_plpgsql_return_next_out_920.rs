//! 9.2.0 — `RETURN NEXT;` with no value appends a row of the OUT
//! parameters, which `RETURNS TABLE (…)`'s columns are too; SPG refused
//! it as a syntax error and did not know a TABLE column as a variable. A
//! SETOF record function's OUT parameters are its columns. When a
//! function is created, a RETURN or RETURN NEXT that does not fit it is
//! refused with PostgreSQL 18.6's code, message and position.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn return_next_with_out_parameters_appends_their_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE FUNCTION s4() RETURNS TABLE (a int, b text) LANGUAGE plpgsql AS $$ \
         DECLARE r record; BEGIN FOR r IN SELECT * FROM t ORDER BY 1 LOOP \
         a := r.a; b := r.b; RETURN NEXT; END LOOP; END $$",
        "CREATE FUNCTION o1(n int, OUT k int, OUT sq int) RETURNS SETOF record \
         LANGUAGE plpgsql AS $$ BEGIN FOR i IN 1..n LOOP k := i; sq := i * i; \
         RETURN NEXT; END LOOP; END $$",
        "CREATE FUNCTION o2(n int, OUT k int) RETURNS SETOF int LANGUAGE plpgsql AS $$ \
         BEGIN FOR i IN 1..n LOOP k := i * 10; RETURN NEXT; END LOOP; END $$",
        "CREATE FUNCTION s8() RETURNS TABLE (x int) LANGUAGE plpgsql AS $$ \
         BEGIN x := 5; RETURN NEXT; x := NULL; RETURN NEXT; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM s4()", "1|x\n2|y\n"),
        ("SELECT b FROM s4() WHERE a = 2", "y\n"),
        ("SELECT s4()", "(1,x)\n(2,y)\n"),
        ("SELECT * FROM o1(3)", "1|1\n2|4\n3|9\n"),
        ("SELECT sq FROM o1(3) WHERE k = 2", "4\n"),
        ("SELECT * FROM o2(2)", "10\n20\n"),
        ("SELECT * FROM s8()", "5\n\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    let f = |sig: &str, body: &str| {
        format!("CREATE FUNCTION {sig} LANGUAGE plpgsql AS $$ BEGIN {body}; END $$")
    };
    let param = "RETURN cannot have a parameter in function";
    for (sql, code, message, hint, at) in [
        (
            f("w1(OUT k int)", "RETURN 5"),
            "42804",
            format!("{param} with OUT parameters"),
            None,
            "5;",
        ),
        (
            f("w2() RETURNS TABLE (a int)", "RETURN 5"),
            "42804",
            format!("{param} returning set"),
            Some("Use RETURN NEXT or RETURN QUERY."),
            "5;",
        ),
        (
            f("w3() RETURNS SETOF int", "RETURN 5"),
            "42804",
            format!("{param} returning set"),
            Some("Use RETURN NEXT or RETURN QUERY."),
            "5;",
        ),
        (
            f("w4(OUT k int) RETURNS SETOF int", "k := 1; RETURN NEXT k"),
            "42804",
            String::from("RETURN NEXT cannot have a parameter in function with OUT parameters"),
            None,
            "k; END",
        ),
        (
            f("s10() RETURNS TABLE (a int)", "RETURN NEXT 1"),
            "42804",
            String::from("RETURN NEXT cannot have a parameter in function with OUT parameters"),
            None,
            "1;",
        ),
        (
            f("s9() RETURNS SETOF int", "RETURN NEXT"),
            "42601",
            String::from("missing expression at or near \";\""),
            None,
            "; END",
        ),
        (
            f("nx() RETURNS int", "RETURN NEXT 1"),
            "42804",
            String::from("cannot use RETURN NEXT in a non-SETOF function"),
            None,
            "RETURN NEXT",
        ),
    ] {
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M'), Some(message), "{sql}");
        assert_eq!(field(&e.body, b'H').as_deref(), hint, "{sql}");
        let p = sql.find(at).map(|i| sql[..i].chars().count() + 1);
        assert_eq!(field(&e.body, b'P'), p.map(|p| p.to_string()), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
