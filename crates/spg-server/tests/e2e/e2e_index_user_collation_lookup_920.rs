//! 9.2.0 — how a collation an index key or a query names is looked up, as
//! on PostgreSQL 18.6: an unqualified one in ON CONFLICT along the search
//! path, `pg_catalog."C"` written in full being the built-in `"C"`, and a
//! range over a key collated otherwise answering by the query's
//! collation. The answers are PostgreSQL's.

use crate::e2e_drop_column_920::start;
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

/// An unqualified `COLLATE "C"` in ON CONFLICT is `pg_catalog`'s unless
/// the search path lists a schema before `pg_catalog` that has one.
const BUILTIN_FIRST: [(&str, &str); 10] = [
    (
        "CREATE COLLATION public.\"C\" (locale = 'C'); CREATE TABLE q (a text); \
         CREATE UNIQUE INDEX qu ON q (a COLLATE public.\"C\")",
        "C CREATE COLLATION\nC CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "E 42P10",
    ),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE public.\"C\") DO NOTHING",
        "C INSERT 0 1",
    ),
    ("SET search_path = public, pg_catalog", "C SET"),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "C INSERT 0 0",
    ),
    ("RESET search_path", "C RESET"),
    (
        "CREATE TABLE q2 (a text); CREATE UNIQUE INDEX q2u ON q2 (a COLLATE \"C\")",
        "C CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO q2 VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "C INSERT 0 1",
    ),
    (
        "INSERT INTO q2 VALUES ('x') ON CONFLICT (a COLLATE public.\"C\") DO NOTHING",
        "E 42P10",
    ),
    (
        "INSERT INTO q2 VALUES ('x') ON CONFLICT (a COLLATE pg_catalog.\"C\") DO NOTHING",
        "C INSERT 0 0",
    ),
];

#[test]
fn on_conflict_reads_an_unqualified_collation_along_the_path() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in BUILTIN_FIRST {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A range over a composite index whose key collation is not its column's
/// answers by the collation the query compares with.
const RANGES: [(&str, &str); 12] = [
    (
        "CREATE TABLE r (a text COLLATE \"en-x-icu\", b int); \
         CREATE INDEX ri ON r (a COLLATE \"C\", b)",
        "C CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO r SELECT x, g FROM unnest(ARRAY['a', 'B', 'b', 'C', 'Z', 'z', 'e', 'E', \
         'é', '_x', '1']) x, generate_series(1, 3) g; ANALYZE r",
        "C INSERT 0 33\nC ANALYZE",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r WHERE a > 'B' AND a < 'z'",
        "T string_agg:25\nD C1,C2,C3,e1,e2,e3,E1,E2,E3,é1,é2,é3\nC SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a COLLATE \"C\", b) FROM r \
         WHERE a COLLATE \"C\" > 'B' AND a COLLATE \"C\" < 'z'",
        "T string_agg:25\nD C1,C2,C3,E1,E2,E3,Z1,Z2,Z3,_x1,_x2,_x3,a1,a2,a3,b1,b2,b3,e1,e2,e3\n\
         C SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r \
         WHERE a >= 'b' AND a <= 'e' AND b = 2",
        "T string_agg:25\nD b2,B2,C2,e2\nC SELECT 1",
    ),
    (
        "CREATE SCHEMA s; CREATE COLLATION s.u (provider = icu, locale = 'und'); \
         CREATE TABLE r2 (a text COLLATE \"C\", b int); CREATE INDEX r2i ON r2 (a COLLATE s.u, b); \
         INSERT INTO r2 SELECT a, b FROM r; ANALYZE r2",
        "C CREATE SCHEMA\nC CREATE COLLATION\nC CREATE TABLE\nC CREATE INDEX\nC INSERT 0 33\n\
         C ANALYZE",
    ),
    ("SET enable_seqscan = off", "C SET"),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r WHERE a > 'B' AND a < 'z'",
        "T string_agg:25\nD C1,C2,C3,e1,e2,e3,E1,E2,E3,é1,é2,é3\nC SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a COLLATE \"C\", b) FROM r \
         WHERE a COLLATE \"C\" BETWEEN 'C' AND 'b' AND b > 1",
        "T string_agg:25\nD C2,C3,E2,E3,Z2,Z3,_x2,_x3,a2,a3,b2,b3\nC SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r2 WHERE a > 'B' AND a < 'z'",
        "T string_agg:25\nD C1,C2,C3,E1,E2,E3,Z1,Z2,Z3,_x1,_x2,_x3,a1,a2,a3,b1,b2,b3,e1,e2,e3\n\
         C SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a COLLATE s.u, b) FROM r2 \
         WHERE a COLLATE s.u > 'B' AND a COLLATE s.u < 'z' AND b <> 2",
        "T string_agg:25\nD C1,C3,e1,e3,E1,E3,é1,é3\nC SELECT 1",
    ),
    (
        "SELECT a, b FROM r2 WHERE a COLLATE s.u >= 'Z' ORDER BY a COLLATE s.u, b LIMIT 4",
        "T a:25 b:23\nD Z|1\nD Z|2\nD Z|3\nC SELECT 3",
    ),
];

#[test]
fn a_range_over_a_key_collated_otherwise_answers_by_the_query_collation() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in RANGES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A key written `pg_catalog."C"` is the built-in `"C"`: pg_indexes names
/// it bare, and ON CONFLICT reaches it by either spelling.
const QUALIFIED: [(&str, &str); 6] = [
    (
        "CREATE TABLE q3 (a text); CREATE UNIQUE INDEX q3u ON q3 (a COLLATE pg_catalog.\"C\")",
        "C CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "SELECT indexdef FROM pg_indexes WHERE indexname = 'q3u'",
        "T indexdef:25\nD CREATE UNIQUE INDEX q3u ON public.q3 USING btree (a COLLATE \"C\")\n\
         C SELECT 1",
    ),
    (
        "INSERT INTO q3 VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "C INSERT 0 1",
    ),
    (
        "INSERT INTO q3 VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "C INSERT 0 0",
    ),
    (
        "INSERT INTO q3 VALUES ('x') ON CONFLICT (a COLLATE pg_catalog.\"C\") DO NOTHING",
        "C INSERT 0 0",
    ),
    (
        "INSERT INTO q3 VALUES ('y') ON CONFLICT (a) DO NOTHING",
        "C INSERT 0 1",
    ),
];

#[test]
fn a_key_written_with_pg_catalog_is_the_builtin_one() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in QUALIFIED {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
