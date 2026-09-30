//! 9.2.0 — only a role that may act as an object's owner changes it.
//!
//! PostgreSQL lets a superuser, the owner or a member of the owner role
//! alter, drop or comment on a type, function, aggregate, conversion,
//! collation, text search configuration or schema; anyone else gets
//! `42501 must be owner of …`, the object named as that statement names
//! it. SPG let any role do all of it. Expected values are PostgreSQL
//! 18.6's for the same statements.

use crate::e2e_collations_920::{notices, start_locale};
use crate::e2e_drop_column_920::{err, one};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: &[&str] = &[
    "CREATE ROLE ow_a",
    "CREATE ROLE ow_b",
    "CREATE ROLE ow_m",
    "GRANT ow_a TO ow_m",
    "CREATE SCHEMA ows AUTHORIZATION ow_a",
    "GRANT CREATE, USAGE ON SCHEMA public TO ow_a, ow_b, ow_m",
    "GRANT USAGE ON SCHEMA ows TO ow_b, ow_m",
    "SET ROLE ow_a",
    "CREATE TYPE ows.e AS ENUM ('a')",
    "CREATE TYPE ows.c AS (x int)",
    "CREATE DOMAIN ows.d AS int",
    "CREATE FUNCTION ows.f(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
    "CREATE FUNCTION ows.sf(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
    "CREATE AGGREGATE ows.ag(int) (SFUNC = ows.sf, STYPE = int)",
    "CREATE CONVERSION ows.cv FOR 'UTF8' TO 'LATIN1' FROM utf8_to_iso8859_1",
    "CREATE COLLATION ows.co (provider = icu, locale = 'und')",
    "CREATE COLLATION co (provider = icu, locale = 'und')",
    "CREATE TEXT SEARCH CONFIGURATION ows.ts (COPY = simple)",
    "CREATE FUNCTION f1(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
    "CREATE VIEW ows.v AS SELECT 1 AS a",
    "CREATE MATERIALIZED VIEW ows.mv AS SELECT 1 AS a",
    "CREATE SEQUENCE ows.s",
    "RESET ROLE",
];

#[test]
fn a_role_that_does_not_own_an_object_cannot_change_it() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    ok(&mut s, "SET ROLE ow_b");
    for (sql, what) in [
        ("ALTER TYPE ows.e RENAME TO e2", "type ows.e"),
        ("ALTER TYPE ows.e OWNER TO ow_b", "type ows.e"),
        ("ALTER TYPE ows.e ADD VALUE 'b'", "type ows.e"),
        ("ALTER TYPE ows.e RENAME VALUE 'a' TO 'z'", "type ows.e"),
        ("ALTER DOMAIN ows.d SET NOT NULL", "type ows.d"),
        ("ALTER DOMAIN ows.d OWNER TO ow_b", "type ows.d"),
        ("ALTER FUNCTION ows.f(int) RENAME TO f2", "function f"),
        ("ALTER FUNCTION ows.f(int) OWNER TO ow_b", "function f"),
        ("ALTER AGGREGATE ows.ag(int) RENAME TO ag2", "function ag"),
        ("ALTER AGGREGATE ows.ag(int) OWNER TO ow_b", "function ag"),
        ("ALTER CONVERSION ows.cv RENAME TO cv2", "conversion cv"),
        ("ALTER CONVERSION ows.cv OWNER TO ow_b", "conversion cv"),
        ("ALTER COLLATION ows.co OWNER TO ow_b", "collation co"),
        ("ALTER COLLATION co REFRESH VERSION", "collation co"),
        (
            "ALTER TEXT SEARCH CONFIGURATION ows.ts OWNER TO ow_b",
            "text search configuration ts",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION ows.ts DROP MAPPING FOR asciiword",
            "text search configuration ows.ts",
        ),
        ("COMMENT ON TYPE ows.c IS 'x'", "type ows.c"),
        ("COMMENT ON DOMAIN ows.d IS 'x'", "type ows.d"),
        ("COMMENT ON FUNCTION ows.f(int) IS 'x'", "function ows.f"),
        (
            "COMMENT ON AGGREGATE ows.ag(int) IS 'x'",
            "aggregate ows.ag",
        ),
        ("COMMENT ON CONVERSION ows.cv IS 'x'", "conversion ows.cv"),
        ("COMMENT ON COLLATION ows.co IS 'x'", "collation ows.co"),
        (
            "COMMENT ON TEXT SEARCH CONFIGURATION ows.ts IS 'x'",
            "text search configuration ows.ts",
        ),
        ("COMMENT ON SCHEMA ows IS 'x'", "schema ows"),
        ("COMMENT ON SCHEMA public IS 'x'", "schema public"),
        ("DROP TYPE ows.c", "type ows.c"),
        ("DROP DOMAIN ows.d", "type ows.d"),
        ("DROP FUNCTION ows.f(int)", "function ows.f"),
        ("DROP FUNCTION f1(int), nope(int)", "function f1"),
        ("DROP AGGREGATE ows.ag(int)", "aggregate ows.ag"),
        ("DROP CONVERSION ows.cv", "conversion ows.cv"),
        ("DROP COLLATION ows.co", "collation ows.co"),
        (
            "DROP TEXT SEARCH CONFIGURATION ows.ts",
            "text search configuration ows.ts",
        ),
        ("DROP SCHEMA ows", "schema ows"),
        ("DROP SCHEMA ows CASCADE", "schema ows"),
        ("ALTER VIEW ows.v RENAME TO v2", "view v"),
        ("ALTER VIEW ows.v OWNER TO ow_b", "view v"),
        (
            "ALTER MATERIALIZED VIEW ows.mv RENAME TO mv2",
            "materialized view mv",
        ),
        ("ALTER SEQUENCE ows.s OWNER TO ow_b", "sequence s"),
        ("ALTER FUNCTION ows.f(int) STABLE", "function ows.f"),
        ("ALTER FUNCTION f1(int) STABLE", "function f1"),
        ("ALTER VIEW ows.v ALTER COLUMN a SET DEFAULT 1", "view v"),
        (
            "ALTER MATERIALIZED VIEW ows.mv SET (fillfactor = 50)",
            "materialized view mv",
        ),
        ("ALTER TYPE ows.e SET SCHEMA public", "type ows.e"),
    ] {
        assert_eq!(
            err(&mut s, sql),
            format!("42501 must be owner of {what}"),
            "{sql}"
        );
    }
    assert_eq!(
        err(&mut s, "DROP FUNCTION nope(int), f1(int)"),
        "42883 function nope(integer) does not exist"
    );
    // what is not there is not refused for want of an owner
    ok(&mut s, "DROP TYPE IF EXISTS nope");
    let missing = err(&mut s, "ALTER TYPE nope ADD VALUE 'x'");
    let no_function = err(&mut s, "ALTER FUNCTION nope(int) STABLE");
    ok(&mut s, "RESET ROLE");
    assert_eq!(err(&mut s, "ALTER TYPE nope ADD VALUE 'x'"), missing);
    assert_eq!(err(&mut s, "ALTER FUNCTION nope(int) STABLE"), no_function);
    // a form SPG does not perform still changes nothing for its owner
    ok(&mut s, "ALTER FUNCTION ows.f(int) STABLE");
    assert_eq!(
        notices(
            &mut s,
            "ALTER VIEW IF EXISTS nope ALTER COLUMN a SET DEFAULT 1"
        ),
        [(
            String::from("relation \"nope\" does not exist, skipping"),
            String::new()
        )]
    );
    for sql in [
        "ALTER VIEW nosch.v ALTER COLUMN a SET DEFAULT 1",
        "ALTER FUNCTION nosch.f(int) STABLE",
        "ALTER MATERIALIZED VIEW nosch.mv SET (fillfactor = 50)",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "3F000 schema \"nosch\" does not exist",
            "{sql}"
        );
    }
    assert_eq!(
        err(&mut s, "ALTER MATERIALIZED VIEW nope SET (fillfactor = 50)"),
        "42P01 relation \"nope\" does not exist"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM pg_type WHERE typnamespace = 'ows'::regnamespace \
             AND typname IN ('e', 'c', 'd')), \
             (SELECT count(*) FROM pg_proc WHERE proname IN ('f', 'ag', 'f1')), \
             (SELECT count(*) FROM pg_conversion WHERE conname = 'cv'), \
             (SELECT count(*) FROM pg_collation WHERE collname = 'co'), \
             (SELECT count(*) FROM pg_ts_config WHERE cfgname = 'ts'), \
             (SELECT count(*) FROM pg_description WHERE description = 'x')"
        ),
        "3|3|1|2|1|0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_member_of_the_owner_role_acts_as_the_owner() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    ok(&mut s, "SET ROLE ow_m");
    for sql in [
        "ALTER FUNCTION ows.f(int) STABLE",
        "ALTER VIEW ows.v ALTER COLUMN a SET DEFAULT 1",
        "ALTER FUNCTION ows.f(int) RENAME TO f2",
        "ALTER CONVERSION ows.cv RENAME TO cv2",
        "COMMENT ON TYPE ows.c IS 'by member'",
        "DROP COLLATION ows.co",
        "ALTER TYPE ows.e OWNER TO ow_m",
        "ALTER TYPE ows.e OWNER TO ow_a",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM pg_proc WHERE proname = 'f2'), \
             (SELECT count(*) FROM pg_conversion WHERE conname = 'cv2'), \
             obj_description('ows.c'::regtype, 'pg_type'), \
             (SELECT count(*) FROM pg_collation WHERE collname = 'co'), \
             (SELECT typowner::regrole::text FROM pg_type WHERE oid = 'ows.e'::regtype)"
        ),
        "1|1|by member|1|ow_a"
    );
    // a superuser is every object's owner
    ok(&mut s, "DROP SCHEMA ows CASCADE");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn only_a_superuser_changes_a_built_in_object() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in ["CREATE ROLE ow_b", "SET ROLE ow_b"] {
        ok(&mut s, sql);
    }
    for (sql, what) in [
        (
            "ALTER CONVERSION utf8_to_iso_8859_1 RENAME TO x",
            "conversion utf8_to_iso_8859_1",
        ),
        (
            "ALTER CONVERSION utf8_to_iso_8859_1 OWNER TO ow_b",
            "conversion utf8_to_iso_8859_1",
        ),
        (
            "DROP CONVERSION pg_catalog.utf8_to_iso_8859_1",
            "conversion pg_catalog.utf8_to_iso_8859_1",
        ),
        (
            "COMMENT ON CONVERSION utf8_to_iso_8859_1 IS 'x'",
            "conversion utf8_to_iso_8859_1",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION english RENAME TO x",
            "text search configuration english",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION english ALTER MAPPING FOR asciiword WITH simple",
            "text search configuration english",
        ),
        (
            "DROP TEXT SEARCH CONFIGURATION simple",
            "text search configuration simple",
        ),
        ("ALTER COLLATION \"C\" RENAME TO c2", "collation C"),
        ("DROP COLLATION \"C\"", "collation C"),
        ("COMMENT ON COLLATION \"C\" IS 'x'", "collation C"),
        ("ALTER AGGREGATE sum(int) RENAME TO s2", "function sum"),
        ("DROP AGGREGATE sum(int)", "aggregate sum"),
    ] {
        assert_eq!(
            err(&mut s, sql),
            format!("42501 must be owner of {what}"),
            "{sql}"
        );
    }
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM pg_conversion WHERE conname = 'utf8_to_iso_8859_1'), \
             (SELECT count(*) FROM pg_ts_config WHERE cfgname = 'english'), \
             to_tsvector('english', 'running')"
        ),
        "1|1|'run':1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_role_that_does_not_own_a_relation_cannot_change_it() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in SETUP.iter().copied().chain([
        "SET ROLE ow_a",
        "CREATE TABLE ows.t (x int)",
        "CREATE INDEX i ON ows.t (x)",
        "CREATE FUNCTION ows.tf() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        "CREATE TRIGGER trg BEFORE INSERT ON ows.t FOR EACH ROW EXECUTE FUNCTION ows.tf()",
        "CREATE POLICY pol ON ows.t USING (true)",
        "CREATE RULE r AS ON INSERT TO ows.t DO ALSO NOTHING",
        "SET ROLE ow_b",
    ]) {
        ok(&mut s, sql);
    }
    for (sql, what) in [
        ("ALTER TABLE ows.t RENAME TO t2", "table t"),
        ("ALTER TABLE ows.t OWNER TO ow_b", "table t"),
        ("ALTER TABLE ows.t SET SCHEMA public", "table t"),
        ("ALTER SEQUENCE ows.s RESTART", "sequence s"),
        ("ALTER SEQUENCE ows.s RENAME TO s2", "sequence s"),
        ("ALTER INDEX ows.i RENAME TO i2", "index i"),
        ("ALTER INDEX ows.i SET (fillfactor = 50)", "index i"),
        ("ALTER POLICY pol ON ows.t RENAME TO pol2", "table t"),
        ("ALTER POLICY pol ON ows.t USING (false)", "table t"),
        ("COMMENT ON TABLE ows.t IS 'x'", "table t"),
        ("COMMENT ON VIEW ows.v IS 'x'", "view v"),
        ("COMMENT ON SEQUENCE ows.s IS 'x'", "sequence s"),
        ("COMMENT ON INDEX ows.i IS 'x'", "index i"),
        ("COMMENT ON COLUMN ows.t.x IS 'x'", "relation t"),
        ("DROP TABLE ows.t", "table t"),
        ("DROP VIEW ows.v", "view v"),
        ("DROP VIEW IF EXISTS ows.v", "view v"),
        ("DROP MATERIALIZED VIEW ows.mv", "materialized view mv"),
        ("DROP SEQUENCE ows.s", "sequence s"),
        ("DROP INDEX ows.i", "index i"),
        ("DROP TRIGGER trg ON ows.t", "relation t"),
        ("DROP POLICY pol ON ows.t", "relation t"),
        ("DROP RULE r ON ows.t", "relation t"),
    ] {
        assert_eq!(
            err(&mut s, sql),
            format!("42501 must be owner of {what}"),
            "{sql}"
        );
    }
    // a list stops at a name that finds nothing, before the next is checked
    let missing = err(&mut s, "DROP VIEW nope, ows.v");
    ok(&mut s, "SET ROLE ow_m");
    ok(&mut s, "ALTER VIEW ows.v RENAME TO v3");
    ok(&mut s, "DROP POLICY pol ON ows.t");
    ok(&mut s, "ALTER TABLE ows.t ADD COLUMN y int");
    ok(&mut s, "RESET ROLE");
    assert_eq!(err(&mut s, "DROP VIEW nope, ows.v3"), missing);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_class \
             WHERE relnamespace = 'ows'::regnamespace AND relkind <> 'c'"
        ),
        "i mv s t v3"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What a rename, a move and a new owner ask besides ownership: CREATE on
/// the schema the object moves to (checked first), CREATE on the schema a
/// renamed object is in (not for a type), and a new owner the current role
/// can become who holds CREATE there.
#[test]
fn a_rename_a_move_and_a_new_owner_need_the_schema_too() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE ROLE ow_a",
        "CREATE ROLE ow_b",
        "CREATE ROLE ow_c",
        "GRANT ow_c TO ow_a",
        "CREATE SCHEMA ows AUTHORIZATION ow_a",
        "CREATE SCHEMA owx",
        "GRANT USAGE ON SCHEMA owx TO ow_a, ow_b, ow_c",
        "GRANT USAGE ON SCHEMA ows TO ow_b, ow_c",
        "SET ROLE ow_a",
        "CREATE TABLE ows.t (x int)",
        "CREATE VIEW ows.v AS SELECT 1 AS a",
        "CREATE SEQUENCE ows.s",
        "CREATE TYPE ows.e AS ENUM ('a')",
        "CREATE FUNCTION ows.f(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION ows.sf(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE AGGREGATE ows.ag(int) (SFUNC = ows.sf, STYPE = int)",
        "CREATE CONVERSION ows.cv FOR 'UTF8' TO 'LATIN1' FROM utf8_to_iso8859_1",
        "CREATE COLLATION ows.co (provider = icu, locale = 'und')",
        "CREATE TEXT SEARCH CONFIGURATION ows.ts (COPY = simple)",
    ] {
        ok(&mut s, sql);
    }
    let refused = |s: &mut std::net::TcpStream, cases: &[(&str, &str)]| {
        for (sql, want) in cases {
            assert_eq!(err(s, sql), format!("42501 {want}"), "{sql}");
        }
    };
    let owx = "permission denied for schema owx";
    let ows = "permission denied for schema ows";
    refused(
        &mut s,
        &[
            ("ALTER TABLE ows.t SET SCHEMA owx", owx),
            ("ALTER AGGREGATE ows.ag(int) SET SCHEMA owx", owx),
            ("ALTER CONVERSION ows.cv SET SCHEMA owx", owx),
            ("ALTER COLLATION ows.co SET SCHEMA owx", owx),
            ("ALTER TEXT SEARCH CONFIGURATION ows.ts SET SCHEMA owx", owx),
            (
                "ALTER TABLE ows.t OWNER TO ow_b",
                "must be able to SET ROLE \"ow_b\"",
            ),
            (
                "ALTER TYPE ows.e OWNER TO ow_b",
                "must be able to SET ROLE \"ow_b\"",
            ),
            (
                "ALTER FUNCTION ows.f(int) OWNER TO ow_b",
                "must be able to SET ROLE \"ow_b\"",
            ),
            (
                "ALTER CONVERSION ows.cv OWNER TO ow_b",
                "must be able to SET ROLE \"ow_b\"",
            ),
            ("ALTER TABLE ows.t OWNER TO ow_c", ows),
            ("ALTER VIEW ows.v OWNER TO ow_c", ows),
            ("ALTER SEQUENCE ows.s OWNER TO ow_c", ows),
            ("ALTER TYPE ows.e OWNER TO ow_c", ows),
            ("ALTER FUNCTION ows.f(int) OWNER TO ow_c", ows),
            ("ALTER AGGREGATE ows.ag(int) OWNER TO ow_c", ows),
            ("ALTER CONVERSION ows.cv OWNER TO ow_c", ows),
            ("ALTER COLLATION ows.co OWNER TO ow_c", ows),
            ("ALTER TEXT SEARCH CONFIGURATION ows.ts OWNER TO ow_c", ows),
        ],
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "REVOKE CREATE ON SCHEMA ows FROM ow_a");
    ok(&mut s, "SET ROLE ow_a");
    refused(
        &mut s,
        &[
            ("ALTER TABLE ows.t RENAME TO t2", ows),
            ("ALTER VIEW ows.v RENAME TO v2", ows),
            ("ALTER SEQUENCE ows.s RENAME TO s2", ows),
            ("ALTER FUNCTION ows.f(int) RENAME TO f2", ows),
            ("ALTER AGGREGATE ows.ag(int) RENAME TO ag2", ows),
            ("ALTER CONVERSION ows.cv RENAME TO cv2", ows),
            ("ALTER COLLATION ows.co RENAME TO co2", ows),
            ("ALTER TEXT SEARCH CONFIGURATION ows.ts RENAME TO ts2", ows),
        ],
    );
    for sql in [
        "ALTER TYPE ows.e RENAME TO e2",
        "ALTER TYPE ows.e2 RENAME TO e",
        "ALTER TABLE ows.t RENAME COLUMN x TO y",
        "ALTER TABLE ows.t ADD COLUMN z int",
        "SET ROLE ow_b",
    ] {
        ok(&mut s, sql);
    }
    refused(
        &mut s,
        &[
            (
                "ALTER TYPE ows.e OWNER TO ow_c",
                "must be owner of type ows.e",
            ),
            (
                "ALTER CONVERSION ows.cv RENAME TO cv3",
                "must be owner of conversion cv",
            ),
            (
                "ALTER TABLE ows.t OWNER TO ow_c",
                "must be owner of table t",
            ),
        ],
    );
    for sql in [
        "RESET ROLE",
        "GRANT CREATE ON SCHEMA ows TO ow_a, ow_c",
        "SET ROLE ow_a",
        "ALTER TABLE ows.t OWNER TO ow_c",
        "ALTER CONVERSION ows.cv OWNER TO ow_c",
        "ALTER FUNCTION ows.f(int) OWNER TO ow_c",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT conowner::regrole::text FROM pg_conversion WHERE conname = 'cv'), \
             (SELECT relowner::regrole::text FROM pg_class WHERE relname = 't' \
             AND relnamespace = 'ows'::regnamespace)"
        ),
        "ow_c|ow_c"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
