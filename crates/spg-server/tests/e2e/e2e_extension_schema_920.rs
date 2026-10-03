//! 9.2.0 — an extension lives in the schema it was installed into, and a
//! user aggregate of that schema stays callable, as on PostgreSQL.
//!
//! `pg_extension` and `pg_proc` placed every extension in `public`
//! whatever `SCHEMA` said. And once any extension was installed into a
//! schema, a qualified call to a user aggregate of that schema over a
//! table was taken for a built-in and answered that the function did not
//! exist. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_extension_reports_its_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE EXTENSION pg_trgm SCHEMA s",
        "CREATE EXTENSION \"uuid-ossp\"",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT extname, extnamespace::regnamespace FROM pg_extension ORDER BY 1"
        ),
        ["pg_trgm|s", "plpgsql|pg_catalog", "uuid-ossp|public"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT proname, pronamespace::regnamespace FROM pg_proc \
             WHERE proname IN ('similarity', 'uuid_generate_v4') ORDER BY 1"
        ),
        ["similarity|s", "uuid_generate_v4|public"]
    );
    assert_eq!(one(&mut s, "SELECT s.similarity('abc', 'abd') > 0"), "t");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_aggregate_in_an_extensions_schema_is_still_an_aggregate() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int)",
        "INSERT INTO s.t VALUES (1), (2)",
        "CREATE TABLE t2 (a int)",
        "INSERT INTO t2 VALUES (5)",
        "CREATE FUNCTION s.acc(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE AGGREGATE s.mysum(int) (sfunc = s.acc, stype = int, initcond = '0')",
        "CREATE EXTENSION pg_trgm SCHEMA s",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT s.mysum(a) FROM s.t", "3"),
        ("SELECT s.mysum(a) FROM t2", "5"),
        ("SELECT s.mysum(x) FROM generate_series(1, 2) x", "3"),
        ("SELECT s.acc(1, 2)", "3"),
        ("SELECT s.mysum(a) FROM (SELECT a FROM s.t) q", "3"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
