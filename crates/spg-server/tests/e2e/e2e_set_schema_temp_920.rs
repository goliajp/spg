//! 9.2.0 — `ALTER {COLLATION | TEXT SEARCH CONFIGURATION | TEXT SEARCH
//! DICTIONARY | CONVERSION | OPERATOR | AGGREGATE | STATISTICS} … SET SCHEMA`
//! refuses `pg_temp` and the session's `pg_temp_N` as a target, as
//! PostgreSQL 18.6 does with 0A000 "cannot move objects into or out of
//! temporary schemas". Such an object moved there, where an unqualified
//! collation name then reached it although PostgreSQL never searches that
//! schema for one. The answers are PostgreSQL's, but for creating these
//! kinds in `pg_temp`, which PostgreSQL accepts and SPG refuses.

use crate::e2e_drop_column_920::start;
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const STEPS: [(&str, &str); 21] = [
    (
        "CREATE COLLATION ty (locale = 'C'); \
         CREATE TEXT SEARCH CONFIGURATION tc (COPY = simple); \
         CREATE TEXT SEARCH DICTIONARY td (TEMPLATE = simple); \
         CREATE CONVERSION cv FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8; \
         CREATE FUNCTION opf(int, int) RETURNS bool LANGUAGE sql AS 'SELECT true'; \
         CREATE OPERATOR ### (LEFTARG = int, RIGHTARG = int, FUNCTION = opf); \
         CREATE AGGREGATE ag(int) (SFUNC = int4pl, STYPE = int); \
         CREATE TABLE st (a int, b int); CREATE STATISTICS sx ON a, b FROM st",
        "C CREATE COLLATION\nC CREATE TEXT SEARCH CONFIGURATION\n\
         C CREATE TEXT SEARCH DICTIONARY\nC CREATE CONVERSION\nC CREATE FUNCTION\n\
         C CREATE OPERATOR\nC CREATE AGGREGATE\nC CREATE TABLE\nC CREATE STATISTICS",
    ),
    // before the session has a temporary namespace
    ("ALTER COLLATION ty SET SCHEMA pg_temp", "E 0A000"),
    ("CREATE TEMP TABLE tt (a int)", "C CREATE TABLE"),
    ("ALTER COLLATION ty SET SCHEMA pg_temp", "E 0A000"),
    ("ALTER COLLATION ty SET SCHEMA pg_temp_1", "E 0A000"),
    // none of these kinds can be made there either, so none is ever moved
    // out of it, nor moved onto the temporary namespace it already sits in
    ("CREATE COLLATION pg_temp.tx (locale = 'C')", "E 0A000"),
    (
        "CREATE TEXT SEARCH CONFIGURATION pg_temp.tx (COPY = simple)",
        "E 0A000",
    ),
    (
        "CREATE TEXT SEARCH DICTIONARY pg_temp.tx (TEMPLATE = simple)",
        "E 0A000",
    ),
    (
        "CREATE CONVERSION pg_temp.tx FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "E 0A000",
    ),
    (
        "CREATE OPERATOR pg_temp.### (LEFTARG = int, RIGHTARG = int, FUNCTION = opf)",
        "E 0A000",
    ),
    (
        "CREATE AGGREGATE pg_temp.tx(int) (SFUNC = int4pl, STYPE = int)",
        "E 0A000",
    ),
    ("CREATE STATISTICS pg_temp.tx ON a, b FROM st", "E 0A000"),
    (
        "ALTER TEXT SEARCH CONFIGURATION tc SET SCHEMA pg_temp",
        "E 0A000",
    ),
    (
        "ALTER TEXT SEARCH DICTIONARY td SET SCHEMA pg_temp",
        "E 0A000",
    ),
    ("ALTER CONVERSION cv SET SCHEMA pg_temp", "E 0A000"),
    (
        "ALTER OPERATOR ### (int, int) SET SCHEMA pg_temp",
        "E 0A000",
    ),
    ("ALTER AGGREGATE ag(int) SET SCHEMA pg_temp", "E 0A000"),
    ("ALTER STATISTICS sx SET SCHEMA pg_temp", "E 0A000"),
    // the collation stays where it was
    ("SELECT 'a' COLLATE ty AS u", "T u:25\nD a\nC SELECT 1"),
    ("SELECT 'a' COLLATE pg_temp.ty AS t", "E 42704"),
    (
        "SELECT count(*) FROM pg_collation c JOIN pg_namespace n ON n.oid = c.collnamespace \
         WHERE collname = 'ty' AND nspname = 'public'",
        "T count:20\nD 1\nC SELECT 1",
    ),
];

#[test]
fn set_schema_never_moves_an_object_into_the_temporary_namespace() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in STEPS {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
