//! 9.2.0 — a `LANGUAGE sql` routine knows whether its body was written in
//! the SQL-standard form (`RETURN …`, `BEGIN ATOMIC … END`) or as a string
//! (`AS '…'`, `AS $$…$$`), and keeps knowing it across a restart. The
//! standard body binds the relations, functions and collations it names
//! when it is made, so it follows a rename of any of them and reads the same
//! objects under any search path; a string body is kept as written and
//! fails once a name in it is gone. `pg_proc.prosrc` is empty and
//! `prosqlbody` set for a standard body, and `pg_get_functiondef` prints it
//! as `RETURN` or `BEGIN ATOMIC`.
//!
//! A string body that read back as the parser prints it (`SELECT g.h()`)
//! was taken for a standard one and rewritten by the rename. Expected
//! values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const MADE: &[&str] = &[
    "CREATE SCHEMA g",
    "CREATE TABLE g.t (v int)",
    "INSERT INTO g.t VALUES (1)",
    "CREATE FUNCTION g.h() RETURNS int LANGUAGE sql RETURN 5",
    "CREATE FUNCTION e1() RETURNS int LANGUAGE sql AS 'SELECT g.h()'",
    "CREATE FUNCTION e4() RETURNS int LANGUAGE sql RETURN g.h()",
    "CREATE FUNCTION e5() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT count(*) FROM g.t; END",
    "CREATE FUNCTION e6() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM g.t'",
    "CREATE TABLE t1 (v int)",
    "INSERT INTO t1 VALUES (1), (2)",
    "CREATE FUNCTION s1() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t1)",
    "CREATE FUNCTION x1() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM t1'",
    "CREATE FUNCTION h1() RETURNS int LANGUAGE sql RETURN 7",
    "CREATE FUNCTION s3() RETURNS int LANGUAGE sql RETURN h1() + 1",
    "CREATE FUNCTION x3() RETURNS int LANGUAGE sql AS 'SELECT h1() + 1'",
    "CREATE COLLATION c1 FROM \"C\"",
    "CREATE FUNCTION s5(text) RETURNS text LANGUAGE sql RETURN $1 COLLATE c1",
    "CREATE FUNCTION x5(text) RETURNS text LANGUAGE sql AS 'SELECT $1 COLLATE c1'",
    "CREATE TABLE t2 (v int)",
    "CREATE PROCEDURE pr1(a int) LANGUAGE sql BEGIN ATOMIC INSERT INTO t2 VALUES (a); END",
    "CREATE PROCEDURE pr2(a int) LANGUAGE sql AS 'INSERT INTO t2 VALUES (a)'",
    "CREATE SCHEMA k2",
    "CREATE TABLE k2.u (v int)",
    "INSERT INTO k2.u VALUES (1), (2), (3)",
    "SET search_path = k2, public",
    "CREATE FUNCTION public.s8() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM u)",
    "RESET search_path",
    "CREATE FUNCTION f7() RETURNS int LANGUAGE sql RETURN 1",
    "CREATE OR REPLACE FUNCTION f7() RETURNS int LANGUAGE sql AS 'SELECT count(*)::int FROM t2'",
    "CREATE FUNCTION f9() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END",
];

const RENAMED: &[&str] = &[
    "ALTER SCHEMA g RENAME TO g2",
    "ALTER TABLE t1 RENAME TO t1r",
    "ALTER FUNCTION h1() RENAME TO h1r",
    "ALTER COLLATION c1 RENAME TO c1r",
    "ALTER TABLE t2 RENAME TO t2r",
    "ALTER TABLE k2.u RENAME TO u2",
];

const KINDS: &str = "SELECT string_agg(proname || ':' || prosrc || ':' || (prosqlbody IS NULL)::text, ' ' \
     ORDER BY proname) FROM pg_proc WHERE proname IN ('e1', 'e4', 'e5', 's1', 'x1', 'pr1', 'f7', 'f9')";

fn def(s: &mut TcpStream, f: &str) -> String {
    one(s, &format!("SELECT pg_get_functiondef('{f}'::regproc)"))
}

fn checks(s: &mut TcpStream) {
    assert_eq!(
        one(s, "SELECT e4(), e5(), s1(), s3(), s5('a'), s8()"),
        "5|1|2|8|a|3"
    );
    // PostgreSQL says `schema "g" does not exist` for e1
    assert!(err(s, "SELECT e1()").contains("g.h()"));
    for (sql, msg) in [
        ("SELECT e6()", "42P01 relation \"g.t\" does not exist"),
        ("SELECT x1()", "42P01 relation \"t1\" does not exist"),
        ("SELECT x3()", "42883 function h1() does not exist"),
        (
            "SELECT x5('a')",
            "42704 collation \"c1\" for encoding \"UTF8\" does not exist",
        ),
        ("SELECT f7()", "42P01 relation \"t2\" does not exist"),
        ("CALL pr2(4)", "42P01 relation \"t2\" does not exist"),
    ] {
        assert_eq!(err(s, sql), msg, "{sql}");
    }
    assert_eq!(
        one(s, KINDS),
        "e1:SELECT g.h():true e4::false e5::false f7:SELECT count(*)::int FROM t2:true \
         f9::false pr1::false s1::false x1:SELECT count(*) FROM t1:true"
    );
    let head = |f: &str, ty: &str| {
        format!("CREATE OR REPLACE FUNCTION public.{f}\n RETURNS {ty}\n LANGUAGE sql\n")
    };
    for (f, body) in [
        ("e4", format!("{}RETURN g2.h()\n", head("e4()", "integer"))),
        (
            "e5",
            format!(
                "{}BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM g2.t;\nEND\n",
                head("e5()", "bigint")
            ),
        ),
        (
            "s1",
            format!(
                "{}RETURN (SELECT count(*) AS count FROM t1r)\n",
                head("s1()", "bigint")
            ),
        ),
        (
            "s3",
            format!("{}RETURN (h1r() + 1)\n", head("s3()", "integer")),
        ),
        (
            "s5",
            format!("{}RETURN ($1 COLLATE c1r)\n", head("s5(text)", "text")),
        ),
        (
            "s8",
            format!(
                "{}RETURN (SELECT count(*) AS count FROM k2.u2)\n",
                head("s8()", "bigint")
            ),
        ),
        (
            "x1",
            format!(
                "{}AS $function$SELECT count(*) FROM t1$function$\n",
                head("x1()", "bigint")
            ),
        ),
        (
            "f9",
            format!(
                "{}BEGIN ATOMIC\n SELECT 1;\n SELECT 2;\nEND\n",
                head("f9()", "SETOF integer")
            ),
        ),
    ] {
        assert_eq!(def(s, f), body, "{f}");
    }
    assert_eq!(
        one(s, "SELECT pg_get_function_sqlbody('x1'::regproc) IS NULL"),
        "t"
    );
    // psql's \df lists a procedure with no result type
    assert_eq!(
        one(
            s,
            "SELECT pg_get_function_result('pr1'::regproc) IS NULL, pg_get_function_result('s1'::regproc)"
        ),
        "t|bigint"
    );
}

#[test]
fn a_standard_body_follows_renames_and_a_string_body_keeps_its_text() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    // what comes after the checkpoint is replayed from the log
    for sql in MADE {
        if sql.contains("f7()") && !sql.contains("REPLACE") {
            ok(&mut s, "CHECKPOINT");
        }
        ok(&mut s, sql);
    }
    ok(&mut s, "CALL pr1(1)");
    for sql in RENAMED {
        ok(&mut s, sql);
    }
    ok(&mut s, "CALL pr1(3)");
    assert_eq!(
        one(&mut s, "SELECT string_agg(v::text, ',') FROM t2r"),
        "1,3"
    );
    let mut child = across_restarts(&dir, child, checks);
    child.kill().unwrap();
    child.wait().unwrap();
}
