//! 9.2.0 — USAGE on a built-in type is checked where a definition names
//! it. After `REVOKE USAGE ON TYPE int4 FROM PUBLIC` a role without it
//! could still declare an `int` column, a domain over `int` or a function
//! taking one; PostgreSQL 18.6 refuses each with 42501 `permission denied
//! for type integer`, an array as its element type, while a cast, a
//! PL/pgSQL variable and the other built-in types stay usable. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_builtin_type_without_usage_is_refused_to_definitions() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE bu1",
        "GRANT CREATE ON SCHEMA public TO bu1",
        "CREATE TABLE tq (a text)",
        "ALTER TABLE tq OWNER TO bu1",
        "REVOKE USAGE ON TYPE int4 FROM PUBLIC",
        "SET ROLE bu1",
    ] {
        ok(&mut s, sql);
    }
    let denied = "permission denied for type integer";
    for sql in [
        "CREATE TABLE t1 (a int)",
        "CREATE TABLE t2 (a bigint, b int8[], c varchar(3), d integer)",
        "CREATE TABLE t3 (a int[])",
        "CREATE TABLE t4 (a serial)",
        "CREATE TABLE t5 (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE t6 AS SELECT 1::int AS a",
        "CREATE VIEW v1 AS SELECT 1::int AS a",
        "ALTER TABLE tq ADD COLUMN b int",
        "ALTER TABLE tq ALTER COLUMN a TYPE int USING 1",
        "CREATE DOMAIN d1 AS int",
        "CREATE TYPE c1 AS (a int)",
        "CREATE FUNCTION f1(x int) RETURNS text LANGUAGE sql AS 'SELECT 1::text'",
        "CREATE FUNCTION f2() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION f3() RETURNS SETOF int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION f4() RETURNS TABLE (x text, y int) LANGUAGE sql AS 'SELECT 1::text, 1'",
        "CREATE FUNCTION f5(OUT x int) LANGUAGE sql AS 'SELECT 1'",
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains("42501") && e.contains(denied), "{sql}: {e}");
    }
    assert_eq!(
        rows(
            &mut s,
            "SELECT 1::int, count(*) FROM pg_class \
             WHERE relname IN ('t1', 't2', 't3', 't4', 't5', 't6', 'v1')"
        ),
        "1|0\n"
    );
    let r = crate::e2e_copy_903::run(
        &mut s,
        "DO $$ DECLARE v int; BEGIN v := 1; RAISE NOTICE '%', v; END $$",
        "",
    );
    assert_eq!((r.error, r.notices), (None, vec![String::from("1")]));
    for sql in [
        "RESET ROLE",
        "REVOKE USAGE ON TYPE text FROM PUBLIC",
        "SET ROLE bu1",
        "CREATE TABLE ok1 (a varchar, b name, c bigint)",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "CREATE TABLE t7 (a text)");
    assert!(e.contains("permission denied for type text"), "{e}");
    // USAGE given back, or a superuser, defines with it again
    for sql in [
        "RESET ROLE",
        "CREATE TABLE ok2 (a int, b text)",
        "GRANT USAGE ON TYPE int4 TO bu1",
        "SET ROLE bu1",
        "CREATE TABLE ok3 (a int[])",
        "CREATE FUNCTION ok4(x int) RETURNS SETOF int LANGUAGE sql AS 'SELECT x'",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
