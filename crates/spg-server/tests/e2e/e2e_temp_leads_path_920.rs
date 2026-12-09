//! 9.2.0 — with `pg_temp` the first schema of the search path that exists
//! (`SET search_path = pg_temp, public`), a CREATE writing a bare name
//! makes its object in the temporary namespace, as on PostgreSQL 18.6.
//!
//! SPG made each in `public`, where it outlived the session: a table,
//! sequence, view or `CREATE TABLE AS` is now temporary, as PostgreSQL
//! makes it. A collation, function, domain, type and the other kinds SPG
//! cannot keep in the temporary namespace are refused (0A000) as their
//! `pg_temp.`-qualified spelling already was, where PostgreSQL makes them
//! there. Expected relation placement is PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const PLACED: &str = "SELECT string_agg(relname || ':' || relpersistence::text, ' ' ORDER BY relname) \
                      FROM pg_class WHERE relname IN ('ttb', 'tsq', 'tvw', 'tas', 'tin', 'tu', \
                      'tn', 'tp', 'pt')";

#[test]
fn a_bare_create_with_pg_temp_first_makes_a_temporary_object() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET search_path = pg_temp, public");
    for (sql, kind) in [
        ("CREATE COLLATION tx (locale = 'C')", "collations"),
        (
            "CREATE FUNCTION tf() RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "functions",
        ),
        ("CREATE DOMAIN tdm AS int", "domains"),
        ("CREATE TYPE tty AS (a int)", "types"),
        ("CREATE TYPE ten AS ENUM ('x')", "types"),
        (
            "CREATE AGGREGATE tag(int) (SFUNC = int4pl, STYPE = int)",
            "aggregates",
        ),
    ] {
        assert_eq!(
            err(&mut s, sql),
            format!("0A000 temporary {kind} are not supported"),
            "{sql}"
        );
    }
    for sql in [
        "CREATE TABLE ttb (a int)",
        "CREATE SEQUENCE tsq",
        "CREATE VIEW tvw AS SELECT 1 AS a",
        "CREATE TABLE tas AS SELECT 1 AS a",
        "SELECT 2 AS a INTO tin",
        "CREATE TABLE public.pt (a int)",
        "INSERT INTO ttb VALUES (1)",
        // a missing schema is passed over, as is `$user` without one
        "SET search_path = nosuch, pg_temp, public",
        "CREATE TABLE tn (a int)",
        "SET search_path = \"$user\", pg_temp, public",
        "CREATE TABLE tu (a int)",
        // pg_temp later on the path leaves creation to the schema before it
        "SET search_path = public, pg_temp",
        "CREATE TABLE tp (a int)",
        "CREATE FUNCTION tf3() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, PLACED),
        "pt:p tas:t tin:t tn:t tp:p tsq:t ttb:t tu:t tvw:t"
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_temp.ttb"), "1");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_collation WHERE collname = 'tx'"
        ),
        "0"
    );
    assert_eq!(one(&mut s, "SELECT nextval('tsq')"), "1");
    // the temporary ones go with the session, a restart's replay included
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, PLACED), "pt:p tp:p");
    let mut other = reconnect(&dir);
    assert_eq!(one(&mut other, "SELECT tf3()"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A materialized view PostgreSQL 18.6 makes temporary there, by the path
/// or written in `pg_temp`, is refused (0A000) as a function is: SPG made
/// it permanent in `public`, or failed with an internal error.
#[test]
fn a_materialized_view_in_the_temporary_namespace_is_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET search_path = pg_temp, public");
    for sql in [
        "CREATE MATERIALIZED VIEW tm AS SELECT 1 AS a",
        "CREATE MATERIALIZED VIEW pg_temp.tm2 AS SELECT 1 AS a",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "0A000 temporary materialized views are not supported",
            "{sql}"
        );
    }
    ok(&mut s, "SET search_path = public, pg_temp");
    ok(&mut s, "CREATE MATERIALIZED VIEW tm3 AS SELECT 1 AS a");
    let placed = "SELECT string_agg(relname || ':' || relpersistence::text, ' ' ORDER BY relname) \
                  FROM pg_class WHERE relname LIKE 'tm%'";
    assert_eq!(one(&mut s, placed), "tm3:p");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The path a CREATE lands on is the one names resolve on: a schema the
/// role may not use is passed over, as on PostgreSQL 18.6, so `pg_temp`
/// after it leads. SPG read the setting and made the table in that schema.
#[test]
fn a_schema_the_role_may_not_use_does_not_come_before_pg_temp() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE ROLE ru LOGIN",
        "GRANT CREATE ON SCHEMA public TO ru",
        "SET ROLE ru",
        "SET search_path = s, pg_temp, public",
        "CREATE TABLE tq (a int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "CREATE MATERIALIZED VIEW tm AS SELECT 1 AS a"),
        "0A000 temporary materialized views are not supported"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT relpersistence FROM pg_class WHERE relname = 'tq'"
        ),
        "t"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
