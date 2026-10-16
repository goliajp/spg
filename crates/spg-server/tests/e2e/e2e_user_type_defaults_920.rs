//! 9.2.0 — a column default that names a type made here, as on
//! PostgreSQL 18.6.
//!
//! A default cast to a domain (`DEFAULT 5::dm`) refused the CREATE TABLE
//! with `type "dm" does not exist`; a composite column's `ROW(…)` default
//! stored a row with every field empty, on INSERT, on `ALTER TABLE … ADD
//! COLUMN` and on `UPDATE … SET c = DEFAULT`; and a default ending in a
//! cast to a domain or a composite named it with its schema whatever the
//! search path. Expected values are PostgreSQL 18.6's for the same
//! statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_default_casting_to_a_domain_is_accepted() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE DOMAIN s.dm AS int CHECK (VALUE > 0)",
        "CREATE DOMAIN dm2 AS int",
        "CREATE TABLE a1 (d dm2 DEFAULT 5::dm2, e dm2 DEFAULT '6'::dm2)",
        "CREATE TABLE a2 (d s.dm DEFAULT 5::s.dm, i int DEFAULT 7::dm2)",
        "INSERT INTO a1 DEFAULT VALUES",
        "INSERT INTO a2 DEFAULT VALUES",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "SELECT d, e FROM a1"), ["5|6"]);
    assert_eq!(ok(&mut s, "SELECT d, i FROM a2"), ["5|7"]);
    let defaults = "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
                    WHERE adrelid = 'public.a2'::regclass ORDER BY adnum";
    assert_eq!(ok(&mut s, defaults), ["(5)::s.dm", "(7)::dm2"]);
    ok(&mut s, "SET search_path = s, public");
    assert_eq!(ok(&mut s, defaults), ["(5)::dm", "(7)::dm2"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_composite_default_keeps_its_fields() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE cp AS (a int, b text)",
        "CREATE TABLE r1 (r cp DEFAULT ROW(2, NULL), r2 cp DEFAULT ROW(3, 'z'), \
         r3 cp DEFAULT (4, 'w'))",
        "INSERT INTO r1 DEFAULT VALUES",
        "INSERT INTO r1 (r) VALUES (DEFAULT)",
        "CREATE TABLE r2 (id int)",
        "INSERT INTO r2 VALUES (1)",
        "ALTER TABLE r2 ADD COLUMN c cp DEFAULT ROW(5, 'v')",
        "ALTER TABLE r2 ADD COLUMN d cp DEFAULT '(6,u)'",
        "ALTER TABLE r2 ADD COLUMN e cp DEFAULT '(7,t)'::cp",
        "INSERT INTO r2 (id) VALUES (2)",
        "UPDATE r2 SET c = ROW(9, 'n') WHERE id = 1",
        "UPDATE r2 SET c = DEFAULT WHERE id = 1",
        "CREATE TABLE q2 (r text DEFAULT ROW(1, 'q')::text)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT r, r2, r3 FROM r1"),
        ["(2,)|(3,z)|(4,w)", "(2,)|(3,z)|(4,w)"]
    );
    assert_eq!(ok(&mut s, "SELECT count(*) FROM r1 WHERE (r).a = 2"), ["2"]);
    assert_eq!(
        ok(&mut s, "SELECT id, c, (c).b FROM r2 ORDER BY id"),
        ["1|(5,v)|v", "2|(5,v)|v"]
    );
    assert_eq!(
        ok(&mut s, "SELECT id, d, (d).b, e, (e).a FROM r2 ORDER BY id"),
        ["1|(6,u)|u|(7,t)|7", "2|(6,u)|u|(7,t)|7"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'q2'::regclass"
        ),
        ["(ROW(1, 'q'))::text"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
