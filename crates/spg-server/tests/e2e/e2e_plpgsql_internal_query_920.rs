//! 9.2.0 — an error PostgreSQL raises while parsing one of a PL/pgSQL
//! statement's queries (a name it cannot resolve, a literal that does not
//! read as its type) carries that query and the position in it, the
//! ErrorResponse's `q` and `p` fields psql shows as LINE and QUERY, and
//! its CONTEXT has no line quoting the statement. The query is the one PG
//! parses: an assignment whole, PERFORM as SELECT, SELECT INTO with its
//! INTO clause blanked, EXECUTE's string. SPG sent neither field, and for
//! EXECUTE pointed `P` into the DO block. Expected values are PG 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The error `sql` answers: `code: message`, then the `p`, `q`, `W` and
/// `P` fields.
fn error(s: &mut std::net::TcpStream, sql: &str) -> [Option<String>; 5] {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let f = |c| field(&e.body, c);
    let head = format!("{}: {}", f(b'C').unwrap(), f(b'M').unwrap());
    [Some(head), f(b'p'), f(b'q'), f(b'W'), f(b'P')]
}

#[test]
fn a_parse_error_in_a_body_names_the_query_it_parsed() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE FUNCTION q1() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE x int;\n\
         BEGIN x := nosuch + 1; RETURN x; END $$",
        "CREATE FUNCTION q2() RETURNS int LANGUAGE plpgsql AS $$\nBEGIN RETURN nofn(1); END $$",
        "CREATE FUNCTION q3() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN IF nosuch > 1 THEN RETURN 1; END IF; RETURN 0; END $$",
        "CREATE FUNCTION q4() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN PERFORM nosuch FROM t; RETURN 0; END $$",
        "CREATE FUNCTION q5() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE v int;\n\
         BEGIN SELECT nosuch INTO v FROM t; RETURN v; END $$",
        "CREATE FUNCTION q6() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN INSERT INTO t VALUES ('x'); RETURN 0; END $$",
        "CREATE FUNCTION q7() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN RAISE NOTICE '%', nosuch; RETURN 0; END $$",
        "CREATE FUNCTION q8() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE x int := nosuch;\n\
         BEGIN RETURN x; END $$",
        "CREATE FUNCTION q9() RETURNS int LANGUAGE plpgsql AS $$\nBEGIN RETURN 'abc'::int; END $$",
        "CREATE FUNCTION q11() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE r record;\n\
         BEGIN FOR r IN SELECT nosuch FROM t LOOP END LOOP; RETURN 0; END $$",
        "CREATE FUNCTION q12() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN UPDATE t SET a = 1 WHERE b = 2; RETURN 0; END $$",
        "CREATE FUNCTION q13() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE x int;\n\
         BEGIN x := 1 +\n   nosuch; RETURN x; END $$",
        "CREATE FUNCTION q14() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE x int := 'abc';\n\
         BEGIN RETURN x; END $$",
        "CREATE FUNCTION d4() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE z int;\n\
         BEGIN z := 'abc'; RETURN z; END $$",
        "CREATE FUNCTION d5() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN IF 'abc'::int = 1 THEN RETURN 1; END IF; RETURN 0; END $$",
    ] {
        ok(&mut s, sql);
    }
    let column = "42703: column \"nosuch\" does not exist";
    let abc = "22P02: invalid input syntax for type integer: \"abc\"";
    let x = "22P02: invalid input syntax for type integer: \"x\"";
    let at = |f: &str, n: u32, kind: &str| format!("PL/pgSQL function {f} line {n} at {kind}");
    let block = "inline_code_block";
    for (sql, head, p, q, context) in [
        (
            "SELECT q1()",
            column,
            "6",
            "x := nosuch + 1",
            at("q1()", 3, "assignment"),
        ),
        (
            "SELECT q2()",
            "42883: function nofn(integer) does not exist",
            "1",
            "nofn(1)",
            at("q2()", 2, "RETURN"),
        ),
        (
            "SELECT q3()",
            column,
            "1",
            "nosuch > 1",
            at("q3()", 2, "IF"),
        ),
        (
            "SELECT q4()",
            column,
            "8",
            "SELECT nosuch FROM t",
            at("q4()", 2, "PERFORM"),
        ),
        (
            "SELECT q5()",
            column,
            "8",
            "SELECT nosuch        FROM t",
            at("q5()", 3, "SQL statement"),
        ),
        (
            "SELECT q6()",
            x,
            "23",
            "INSERT INTO t VALUES ('x')",
            at("q6()", 2, "SQL statement"),
        ),
        ("SELECT q7()", column, "1", "nosuch", at("q7()", 2, "RAISE")),
        (
            "SELECT q8()",
            column,
            "1",
            "nosuch",
            String::from(
                "PL/pgSQL function q8() line 2 during statement block local variable initialization",
            ),
        ),
        (
            "SELECT q9()",
            abc,
            "1",
            "'abc'::int",
            at("q9()", 2, "RETURN"),
        ),
        (
            "SELECT q11()",
            column,
            "8",
            "SELECT nosuch FROM t",
            at("q11()", 3, "FOR over SELECT rows"),
        ),
        (
            "SELECT q12()",
            "42703: column \"b\" does not exist",
            "26",
            "UPDATE t SET a = 1 WHERE b = 2",
            at("q12()", 2, "SQL statement"),
        ),
        (
            "SELECT q13()",
            column,
            "13",
            "x := 1 +\n   nosuch",
            at("q13()", 3, "assignment"),
        ),
        (
            "SELECT d4()",
            abc,
            "6",
            "z := 'abc'",
            at("d4()", 3, "assignment"),
        ),
        (
            "SELECT d5()",
            abc,
            "1",
            "'abc'::int = 1",
            at("d5()", 2, "IF"),
        ),
        (
            "DO $$ BEGIN PERFORM 1 + 'x'::int; END $$",
            x,
            "12",
            "SELECT 1 + 'x'::int",
            at(block, 1, "PERFORM"),
        ),
        (
            "DO $$ BEGIN EXECUTE 'SELECT nosuch FROM t'; END $$",
            column,
            "8",
            "SELECT nosuch FROM t",
            at(block, 1, "EXECUTE"),
        ),
    ] {
        let [h, ip, iq, w, outer] = error(&mut s, sql);
        assert_eq!(h.as_deref(), Some(head), "{sql}");
        assert_eq!(ip.as_deref(), Some(p), "{sql}");
        assert_eq!(iq.as_deref(), Some(q), "{sql}");
        assert_eq!(w.as_deref(), Some(context.as_str()), "{sql}");
        assert_eq!(outer, None, "{sql}");
    }
    // converting the value to the variable's type, or failing as it runs,
    // is not parsing
    for (sql, head, context) in [
        (
            "SELECT q14()",
            abc,
            "PL/pgSQL function q14() line 2 during statement block local variable initialization",
        ),
        // the IF around the failing block parses a literal of that text
        (
            "DO $$ DECLARE x text := 'abc'; BEGIN IF x = 'abc' THEN \
             DECLARE z int := 'abc'; BEGIN END; END IF; END $$",
            abc,
            "PL/pgSQL function inline_code_block line 1 during statement block local variable \
             initialization",
        ),
        (
            "DO $$ BEGIN EXECUTE 'SELECT 1/0'; END $$",
            "22012: division by zero",
            "SQL statement \"SELECT 1/0\"\nPL/pgSQL function inline_code_block line 1 at EXECUTE",
        ),
    ] {
        let [h, ip, iq, w, _] = error(&mut s, sql);
        assert_eq!(h.as_deref(), Some(head), "{sql}");
        assert_eq!((ip, iq), (None, None), "{sql}");
        assert_eq!(w.as_deref(), Some(context), "{sql}");
    }
    // a handler reads the message and the routine's line alone
    for (stmt, message) in [
        (
            "SELECT nosuch INTO q FROM t",
            "column \"nosuch\" does not exist",
        ),
        (
            "INSERT INTO t VALUES ('x')",
            "invalid input syntax for type integer: \"x\"",
        ),
    ] {
        let msgs = query(
            &mut s,
            &format!(
                "DO $$ DECLARE m text; q text; BEGIN {stmt};\n\
                 EXCEPTION WHEN OTHERS THEN GET STACKED DIAGNOSTICS m = MESSAGE_TEXT, \
                 q = PG_EXCEPTION_CONTEXT;\nRAISE NOTICE '[%] [%]', m, q; END $$"
            ),
        );
        let notice = msgs.iter().find(|m| m.ty == b'N').expect("notice");
        assert_eq!(
            field(&notice.body, b'M'),
            Some(format!(
                "[{message}] [PL/pgSQL function inline_code_block line 1 at SQL statement]"
            )),
            "{stmt}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
