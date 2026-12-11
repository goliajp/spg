//! 9.2.0 — a drop in one database leaves another database's views alone.
//!
//! Each database here holds views, a materialized view and the objects
//! they read under the same names as objects another database creates
//! and drops. A drop looked for dependents in every database: `DROP
//! TABLE` was refused because of the other database's views, and with
//! `CASCADE` it dropped them. Both directions are checked: views in the
//! datadir's own database with drops in a created one, and the reverse.
//! Expected values are PostgreSQL 18.6's for the same statements; the
//! views are read again after the server is killed, and after a
//! checkpoint and another kill.

use crate::e2e_database_listing_900::open;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};
use std::net::TcpStream;

const VIEWS: [&str; 20] = [
    "CREATE TABLE public.t (a int, b int)",
    "INSERT INTO public.t VALUES (1, 2)",
    "CREATE VIEW v AS SELECT a FROM public.t",
    "CREATE MATERIALIZED VIEW m AS SELECT a FROM public.t",
    "CREATE SEQUENCE s",
    "CREATE VIEW vs AS SELECT last_value FROM public.s",
    "CREATE TABLE td (id int DEFAULT nextval('s'))",
    "CREATE SCHEMA sa",
    "CREATE TABLE sa.t (a int)",
    "CREATE VIEW sa.v AS SELECT a FROM sa.t",
    "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'select $1 + 1'",
    "CREATE VIEW vf AS SELECT f(a) FROM public.t",
    "CREATE TYPE ty AS ENUM ('x', 'y')",
    "CREATE VIEW vt AS SELECT 'x'::ty AS c",
    "CREATE AGGREGATE agg(int) (sfunc = int4pl, stype = int, initcond = '0')",
    "CREATE VIEW va AS SELECT agg(a) FROM public.t",
    "CREATE TEXT SEARCH CONFIGURATION cfg (copy = simple)",
    "CREATE VIEW vc AS SELECT to_tsvector('cfg'::regconfig, 'hello') AS c",
    "CREATE TABLE ti (x text)",
    "CREATE INDEX ti_c ON ti (to_tsvector('cfg'::regconfig, x))",
];

const DROPS: [&str; 27] = [
    "CREATE TABLE public.t (a int, b int)",
    "DROP TABLE public.t",
    "CREATE TABLE public.t (a int, b int)",
    "DROP TABLE public.t CASCADE",
    "CREATE TABLE public.t (a int, b int)",
    "ALTER TABLE public.t DROP COLUMN a",
    "DROP TABLE public.t",
    "CREATE SEQUENCE s",
    "DROP SEQUENCE s",
    "CREATE SCHEMA sa",
    "CREATE TABLE sa.t (a int)",
    "DROP SCHEMA sa CASCADE",
    "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'select $1 + 1'",
    "ALTER FUNCTION f(int) RENAME TO g",
    "DROP FUNCTION g(int)",
    "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'select $1 + 1'",
    "DROP FUNCTION f(int) CASCADE",
    "CREATE TYPE ty AS ENUM ('x', 'y')",
    "ALTER TYPE ty RENAME TO ty2",
    "DROP TYPE ty2",
    "CREATE TYPE ty AS ENUM ('x', 'y')",
    "DROP TYPE ty CASCADE",
    "CREATE AGGREGATE agg(int) (sfunc = int4pl, stype = int, initcond = '0')",
    "DROP AGGREGATE agg(int) CASCADE",
    "CREATE TEXT SEARCH CONFIGURATION cfg (copy = simple)",
    "DROP TEXT SEARCH CONFIGURATION cfg CASCADE",
    "CREATE TABLE public.t (a int, b int)",
];

/// What the views answer, as PostgreSQL 18.6 does once the other database
/// has run [`DROPS`].
const READS: [(&str, &str); 12] = [
    ("SELECT * FROM v", "1"),
    ("SELECT * FROM m", "1"),
    ("SELECT * FROM vs", "1"),
    (
        "SELECT column_default FROM information_schema.columns WHERE table_name = 'td'",
        "nextval('s'::regclass)",
    ),
    ("SELECT count(*) FROM sa.v", "0"),
    ("SELECT * FROM vf", "2"),
    ("SELECT * FROM vt", "x"),
    ("SELECT * FROM va", "1"),
    ("SELECT * FROM vc", "'hello':1"),
    (
        "SELECT indexname FROM pg_indexes WHERE tablename = 'ti'",
        "ti_c",
    ),
    (
        "SELECT replace(pg_get_viewdef('vf'::regclass), chr(10), ' ')",
        " SELECT f(a) AS f    FROM t;",
    ),
    (
        "SELECT pg_get_viewdef('vt'::regclass)",
        " SELECT 'x'::ty AS c;",
    ),
];

/// Every statement of `sql` that failed, with its error.
fn failures(s: &mut TcpStream, sql: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in sql {
        if let Err(e) = q(s, stmt) {
            out.push(format!("{stmt}: {e}"));
        }
    }
    out
}

/// Every read of [`READS`] that did not answer as PostgreSQL does.
fn wrong_reads(s: &mut TcpStream) -> Vec<String> {
    let mut out = Vec::new();
    for (sql, want) in READS {
        match q(s, sql) {
            Ok(rows) if rows == [want] => {}
            got => out.push(format!("{sql}: {got:?}")),
        }
    }
    out
}

/// The views in database `views_in`, the drops in database `drops_in`
/// ("" is the datadir's own): no drop is refused, and the views answer as
/// PostgreSQL's do, live and after restarts.
fn drops_leave_the_other_database_alone(views_in: &str, drops_in: &str) {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE DATABASE r");
    let addr = || std::fs::read_to_string(dir.join("addr")).unwrap();
    let session = |db: &str| {
        if db.is_empty() {
            connect(&addr())
        } else {
            open(&addr(), db)
        }
    };
    for sql in VIEWS {
        ok(&mut session(views_in), sql);
    }
    let refused = failures(&mut session(drops_in), &DROPS);
    let wrong = wrong_reads(&mut session(views_in));
    assert_eq!((refused, wrong), (Vec::new(), Vec::new()));
    let check = |_: &mut TcpStream| {
        assert_eq!(wrong_reads(&mut session(views_in)), Vec::<String>::new());
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn drops_in_a_created_database_leave_the_datadirs_views() {
    drops_leave_the_other_database_alone("", "r");
}

#[test]
fn drops_in_the_datadirs_database_leave_a_created_ones_views() {
    drops_leave_the_other_database_alone("r", "");
}
