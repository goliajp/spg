//! 9.2.0 — every enum, domain and composite type has an array type
//! (`_mood` for `mood`), as on PostgreSQL.
//!
//! There was none: `'{a,b}'::mood[]` answered that `mood_array` does not
//! exist, a function could not take `mood[]`, and a column declared
//! `mood[]` reported `mood` and refused `'{a,b}'`, while one declared
//! `posint[]` or `pair[]` was stored as a single value. A user function's
//! arguments were not read as its parameter types either (`g(int[])`
//! refused `'{1,2}'`), and a value of a user type it returned came back
//! NULL. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use std::net::TcpStream;

const TYPES: [&str; 3] = [
    "CREATE TYPE mood AS ENUM ('a', 'b')",
    "CREATE DOMAIN posint AS int CHECK (VALUE > 0)",
    "CREATE TYPE pair AS (x int, y text)",
];

fn with_types(s: &mut TcpStream) {
    for sql in TYPES {
        ok(s, sql);
    }
}

#[test]
fn each_user_type_has_an_array_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    with_types(&mut s);
    let check = |s: &mut TcpStream| {
        assert_eq!(
            ok(
                s,
                "SELECT t.typname, t.typcategory, t.typelem::regtype, t.typalign, \
                 t.oid = e.typarray, t.typnamespace = e.typnamespace \
                 FROM pg_type t JOIN pg_type e ON e.oid = t.typelem \
                 WHERE t.typname IN ('_mood', '_posint', '_pair') ORDER BY 1"
            ),
            [
                "_mood|A|mood|i|t|t",
                "_pair|A|pair|d|t|t",
                "_posint|A|posint|i|t|t"
            ]
        );
        assert_eq!(
            one(
                s,
                "SELECT '_mood'::regtype::text || ',' || 'mood[]'::regtype::text || ',' \
                 || format_type('_pair'::regtype, NULL) || ',' \
                 || ('posint[]'::regtype::oid = (SELECT typarray FROM pg_type WHERE typname = 'posint'))"
            ),
            "mood[],mood[],pair[],true"
        );
        assert_eq!(
            one(
                s,
                "SELECT (SELECT typarray FROM pg_type WHERE typname = 'mood')::regtype::text || ',' \
                 || (SELECT deptype::text FROM pg_depend WHERE classid = 'pg_type'::regclass \
                 AND objid = '_mood'::regtype AND refobjid = 'mood'::regtype)"
            ),
            "mood[],i"
        );
    };
    let child = across_restarts(&dir, child, check);
    drop(child);
}

#[test]
fn a_value_casts_to_an_array_of_a_user_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    with_types(&mut s);
    for (sql, want) in [
        (
            "SELECT '{a,b}'::mood[], pg_typeof('{a}'::mood[])",
            "{a,b}|mood[]",
        ),
        ("SELECT ARRAY['a','b']::mood[]", "{a,b}"),
        ("SELECT ('{a,b}'::mood[])[2]", "b"),
        ("SELECT 'a'::mood = ANY('{a,b}'::mood[])", "t"),
        (
            "SELECT '{1,2}'::posint[], pg_typeof('{1}'::posint[])",
            "{1,2}|posint[]",
        ),
        ("SELECT '{\"(01, x)\"}'::pair[]", "{\"(1,\\\" x\\\")\"}"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(ok(&mut s, "SELECT unnest('{a,b}'::mood[])"), ["a", "b"]);
    for (sql, want) in [
        (
            "SELECT '{c}'::mood[]",
            "22P02 invalid input value for enum mood: \"c\"",
        ),
        (
            "SELECT '{0}'::posint[]",
            "23514 value for domain posint violates check constraint \"posint_check\"",
        ),
        (
            "SELECT '{\"(z,1)\"}'::pair[]",
            "22P02 invalid input syntax for type integer: \"z\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_column_holds_an_array_of_a_user_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    with_types(&mut s);
    for sql in [
        "CREATE TABLE t (id int, m mood[], p posint[], q pair[])",
        "INSERT INTO t VALUES (1, '{a,b}', '{1,2}', ARRAY[ROW(1,'x')::pair])",
        "INSERT INTO t VALUES (2, NULL, NULL, '{\"(02, y)\"}')",
        "CREATE TABLE tp (q pair)",
        "INSERT INTO tp VALUES ('(1,x)'), ('(2,y)')",
        "CREATE DOMAIN ia AS int[]",
        "CREATE TABLE ta (a ia, p posint[])",
        "INSERT INTO ta VALUES ('{1,2}', '{5,6}')",
        "CREATE TABLE tq (p posint[])",
        "INSERT INTO tq VALUES ('{5,6}'), ('{10}'), ('{9}')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "INSERT INTO t VALUES (3, '{c}')",
            "22P02 invalid input value for enum mood: \"c\"",
        ),
        (
            "INSERT INTO t (id, m) VALUES (3, '{c}')",
            "22P02 invalid input value for enum mood: \"c\"",
        ),
        (
            "INSERT INTO t VALUES (3, NULL, '{0}')",
            "23514 value for domain posint violates check constraint \"posint_check\"",
        ),
        (
            "UPDATE t SET m = '{z}'",
            "22P02 invalid input value for enum mood: \"z\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    let check = |s: &mut TcpStream| {
        assert_eq!(
            ok(s, "SELECT m, p, q FROM t ORDER BY id"),
            ["{a,b}|{1,2}|{\"(1,x)\"}", "NULL|NULL|{\"(2,\\\" y\\\")\"}"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT format_type(atttypid, atttypmod), attndims FROM pg_attribute \
                 WHERE attrelid = 't'::regclass AND attnum > 1 ORDER BY attnum"
            ),
            ["mood[]|1", "posint[]|1", "pair[]|1"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT data_type, udt_name, domain_name IS NULL FROM information_schema.columns \
                 WHERE table_name = 't' AND column_name <> 'id' ORDER BY ordinal_position"
            ),
            ["ARRAY|_mood|t", "ARRAY|_posint|t", "ARRAY|_pair|t"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT format_type(atttypid, atttypmod), attndims FROM pg_attribute \
                 WHERE attrelid = 'ta'::regclass AND attnum > 0 ORDER BY attnum"
            ),
            ["ia|0", "posint[]|1"]
        );
        assert_eq!(
            one(s, "SELECT a, pg_typeof(a), p[1] + 1 FROM ta"),
            "{1,2}|ia|6"
        );
        assert_eq!(
            ok(s, "SELECT p FROM tq ORDER BY p"),
            ["{5,6}", "{9}", "{10}"]
        );
        assert_eq!(
            one(
                s,
                "SELECT pg_typeof(m), pg_typeof(p), pg_typeof(q) FROM t WHERE id = 1"
            ),
            "mood[]|posint[]|pair[]"
        );
        assert_eq!(
            one(
                s,
                "SELECT array_agg(q ORDER BY q), pg_typeof(array_agg(q)) FROM tp"
            ),
            "{\"(1,x)\",\"(2,y)\"}|pair[]"
        );
    };
    let child = across_restarts(&dir, child, check);
    drop(child);
}

#[test]
fn a_function_takes_and_returns_an_array_of_a_user_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    with_types(&mut s);
    for sql in [
        "CREATE FUNCTION f(m mood[]) RETURNS int LANGUAGE sql AS 'SELECT array_length($1, 1)'",
        "CREATE FUNCTION k(m mood[]) RETURNS mood[] LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION g(x int[]) RETURNS int LANGUAGE sql AS 'SELECT array_length($1, 1)'",
        "CREATE FUNCTION h(m mood) RETURNS text LANGUAGE sql AS 'SELECT $1::text'",
        "CREATE FUNCTION r(x int) RETURNS posint LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION p(m mood[]) RETURNS text LANGUAGE plpgsql AS \
         $$ BEGIN RETURN pg_typeof(m)::text || array_length(m, 1); END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT f('{a,b,a}')", "3"),
        ("SELECT k('{b}'), pg_typeof(k('{b}'))", "{b}|mood[]"),
        ("SELECT g('{1,2}')", "2"),
        ("SELECT h('a')", "a"),
        ("SELECT r(4)", "4"),
        ("SELECT p('{a,b}')", "mood[]2"),
        (
            "SELECT proargtypes::text = ('_mood'::regtype::oid)::text FROM pg_proc WHERE proname = 'f'",
            "t",
        ),
        (
            "SELECT pg_get_function_arguments('k'::regproc) || ',' || pg_get_function_result('k'::regproc)",
            "m mood[],mood[]",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT f('{a,c}')",
            "22P02 invalid input value for enum mood: \"c\"",
        ),
        (
            "SELECT h('c')",
            "22P02 invalid input value for enum mood: \"c\"",
        ),
        (
            "SELECT r(0)",
            "23514 value for domain posint violates check constraint \"posint_check\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_array_type_follows_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    with_types(&mut s);
    for sql in [
        "CREATE TABLE t (m mood[])",
        "CREATE FUNCTION f(m mood[]) RETURNS int LANGUAGE sql AS 'SELECT array_length($1, 1)'",
        "CREATE FUNCTION h(m mood) RETURNS mood LANGUAGE sql AS 'SELECT $1'",
        "ALTER TYPE mood RENAME TO mood2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT typname FROM pg_type WHERE typname LIKE '%mood%' ORDER BY 1"
        ),
        ["_mood2", "mood2"]
    );
    for sql in [
        "CREATE SCHEMA s",
        "ALTER TYPE mood2 SET SCHEMA s",
        "ALTER SCHEMA s RENAME TO s2",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT format_type(atttypid, NULL) FROM pg_attribute \
             WHERE attrelid = 't'::regclass AND attname = 'm'",
            "s2.mood2[]",
        ),
        (
            "SELECT string_agg(pg_get_function_arguments(oid), ',' ORDER BY proname) \
             FROM pg_proc WHERE proname IN ('f', 'h')",
            "m s2.mood2[],m s2.mood2",
        ),
        (
            "SELECT f('{a}'), h('b'), 's2._mood2'::regtype",
            "1|b|s2.mood2[]",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn dropping_a_type_takes_its_array_and_what_uses_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    with_types(&mut s);
    for sql in [
        "CREATE TABLE t (m mood[])",
        "CREATE FUNCTION f(m mood[]) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION h(m mood) RETURNS mood LANGUAGE sql AS 'SELECT m'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "DROP TYPE mood"),
        (
            String::from("2BP01 cannot drop type mood because other objects depend on it"),
            String::from(
                "column m of table t depends on type mood[]\n\
                 function f(mood[]) depends on type mood[]\n\
                 function h(mood) depends on type mood"
            )
        )
    );
    assert_eq!(
        notices(&mut s, "DROP TYPE mood CASCADE"),
        [(
            String::from("drop cascades to 3 other objects"),
            String::from(
                "drop cascades to column m of table t\n\
                 drop cascades to function f(mood[])\n\
                 drop cascades to function h(mood)"
            )
        )]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM pg_type WHERE typname LIKE '%mood%') || ',' \
             || (SELECT count(*) FROM pg_proc WHERE proname IN ('f', 'h'))"
        ),
        "0,0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
