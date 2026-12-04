//! 9.2.0 — `(a, c) > (1, 2)` is one comparison of two rows, as in
//! PostgreSQL 18.6: pair by pair, each entry evaluated at most once and only
//! when the pairs before it were equal. SPG expanded it into
//! `a > 1 OR (a = 1 AND c > 2)` while parsing, so `(nextval('s'), 3) > (1, 2)`
//! read the sequence twice and answered false; and a view, a CHECK and an
//! index predicate were written back as that expansion where PostgreSQL
//! writes `ROW(a, c) > ROW(1, 2)`, `=` as a group of its own. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn each_entry_of_a_row_comparison_is_evaluated_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE s1",
        "CREATE SEQUENCE s2",
        "CREATE SEQUENCE s3",
        "CREATE SEQUENCE s4",
        "CREATE SEQUENCE s5",
        "CREATE TABLE lt (a int, b int)",
        "INSERT INTO lt VALUES (1,1),(1,2),(2,1),(2,2),(3,3)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT (nextval('s1'), 3) > (1, 2)", "t\n"),
        ("SELECT currval('s1')", "1\n"),
        ("SELECT (nextval('s2'), 3) < (2, 2)", "t\n"),
        ("SELECT currval('s2')", "1\n"),
        (
            "SELECT (1, nextval('s3')) >= (1, 0), currval('s3')",
            "t|1\n",
        ),
        (
            "SELECT (nextval('s3'), nextval('s3')) <= (nextval('s3'), 100), currval('s3')",
            "t|3\n",
        ),
        ("SELECT (2, 1) > (nextval('s3'), 0), currval('s3')", "f|4\n"),
        ("SELECT (nextval('s3'), 1) = (8, 1), currval('s3')", "f|5\n"),
        (
            "SELECT (nextval('s3'), 1) <> (9, 1), currval('s3')",
            "t|6\n",
        ),
        // the second entry is read only for the rows whose first is equal
        (
            "SELECT count(*) FROM lt WHERE (a, nextval('s4')) > (1, 0)",
            "5\n",
        ),
        ("SELECT currval('s4')", "2\n"),
        (
            "SELECT (nextval('s5'), 3) > (SELECT 1, 2), currval('s5')",
            "t|1\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_row_comparison_answers_null_where_its_deciding_pair_is_null() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let sql = "SELECT l.v, r.v, \
        (l.a, l.b) < (r.a, r.b), (l.a, l.b) <= (r.a, r.b), \
        (l.a, l.b) > (r.a, r.b), (l.a, l.b) >= (r.a, r.b), \
        (l.a, l.b) = (r.a, r.b), (l.a, l.b) <> (r.a, r.b) \
        FROM (VALUES ('1,1',1,1),('1,N',1,null),('N,1',null,1),('N,N',null::int,null::int),\
        ('2,N',2,null),('0,N',0,null)) l(v,a,b), \
        (VALUES ('1,1',1,1),('1,2',1,2),('2,0',2,0),('N,1',null::int,1),('1,N',1,null::int)) r(v,a,b) \
        ORDER BY 1, 2";
    let want = "0,N|1,1|t|t|f|f|f|t\n0,N|1,2|t|t|f|f|f|t\n0,N|1,N|t|t|f|f|f|t\n\
        0,N|2,0|t|t|f|f|f|t\n0,N|N,1||||||\n1,1|1,1|f|t|f|t|t|f\n1,1|1,2|t|t|f|f|f|t\n\
        1,1|1,N||||||\n1,1|2,0|t|t|f|f|f|t\n1,1|N,1||||||\n1,N|1,1||||||\n1,N|1,2||||||\n\
        1,N|1,N||||||\n1,N|2,0|t|t|f|f|f|t\n1,N|N,1||||||\n2,N|1,1|f|f|t|t|f|t\n\
        2,N|1,2|f|f|t|t|f|t\n2,N|1,N|f|f|t|t|f|t\n2,N|2,0||||||\n2,N|N,1||||||\n\
        N,1|1,1||||||\nN,1|1,2|||||f|t\nN,1|1,N||||||\nN,1|2,0|||||f|t\nN,1|N,1||||||\n\
        N,N|1,1||||||\nN,N|1,2||||||\nN,N|1,N||||||\nN,N|2,0||||||\nN,N|N,1||||||\n";
    assert_eq!(rows(&mut s, sql), want);
    for (sql, want) in [
        (
            "SELECT (1, 2, null) < (1, 3, 0), (1, null, 3) < (1, 2, 0), \
             (null, 1, 1) < (1, 1, 1), (1, 2, null) < (1, 2, 5), (1, 2, null) <= (1, 2, 5), \
             (1, 2, 3) <= (1, 2, 3)",
            "t|||||t\n",
        ),
        (
            "SELECT (1, 2.5) > (1, 2), (1::bigint, 'b'::text) < (1, 'c'), (1, 'a') < (1, 'b'), \
             ('x', 1) > ('w', 9), (1.0, 2) = (1, 2.0)",
            "t|t|t|t|t\n",
        ),
        ("SELECT ('a' COLLATE \"C\", 1) < ('B', 1)", "f\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_row_comparison_is_written_back_whole() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE rc (a int, c int)",
        "INSERT INTO rc VALUES (1,2),(1,3),(2,1),(null,2),(1,null),(null,null),(0,5)",
        "CREATE VIEW rv1 AS SELECT * FROM rc WHERE (a, c) > (1, 2)",
        "CREATE VIEW rv2 AS SELECT * FROM rc WHERE row(a, c) = row(1, 2) AND a IS NOT NULL",
        "CREATE VIEW rv7 AS SELECT * FROM rc WHERE (a, c) <= (1, 2)",
        "CREATE VIEW rv9 AS SELECT (a, c) < (1, 2) AS lt FROM rc",
        "ALTER TABLE rc ADD CONSTRAINT rcc CHECK ((a, c) > (0, 0))",
        "CREATE INDEX rci ON rc (a) WHERE (a, c) >= (1, 1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('rv1'::regclass)",
            " SELECT a,\n    c\n   FROM rc\n  WHERE (ROW(a, c) > ROW(1, 2));\n",
        ),
        (
            "SELECT pg_get_viewdef('rv2'::regclass)",
            " SELECT a,\n    c\n   FROM rc\n  WHERE (((a = 1) AND (c = 2)) AND (a IS NOT NULL));\n",
        ),
        (
            "SELECT pg_get_viewdef('rv7'::regclass)",
            " SELECT a,\n    c\n   FROM rc\n  WHERE (ROW(a, c) <= ROW(1, 2));\n",
        ),
        (
            "SELECT pg_get_viewdef('rv9'::regclass)",
            " SELECT (ROW(a, c) < ROW(1, 2)) AS lt\n   FROM rc;\n",
        ),
        (
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'rcc'",
            "CHECK ((ROW(a, c) > ROW(0, 0)))\n",
        ),
        (
            "SELECT pg_get_indexdef('rci'::regclass)",
            "CREATE INDEX rci ON public.rc USING btree (a) WHERE (ROW(a, c) >= ROW(1, 1))\n",
        ),
        ("SELECT * FROM rv1 ORDER BY 1, 2", "1|3\n2|1\n"),
        ("SELECT * FROM rv2", "1|2\n"),
        ("SELECT * FROM rv7 ORDER BY 1, 2", "0|5\n1|2\n"),
        ("SELECT count(*) FROM rv9 WHERE lt IS NULL", "3\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Each pair takes the casts it takes as a comparison of its own: an
/// untyped literal against a timestamptz is read in the session zone, also
/// where the comparison is kept whole for a subquery entry. A built-in
/// written with its schema is the same function, read once.
#[test]
fn each_pair_of_a_row_comparison_is_cast_as_its_own_comparison() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "SET timezone = 'Asia/Tokyo'",
        "CREATE TABLE z (t timestamptz, id int)",
        "INSERT INTO z VALUES ('2026-01-01 05:00+09', 1)",
        "CREATE SEQUENCE s3",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT count(*) FROM z WHERE (t, id) > ('2026-01-01 00:00', 0)",
            "1\n",
        ),
        (
            "SELECT count(*) FROM z WHERE (t, id) >= ('2026-01-01 05:00', 1)",
            "1\n",
        ),
        ("SELECT (t, id) < ('2026-01-01 05:00:01', 0) FROM z", "t\n"),
        (
            "SELECT count(*) FROM z WHERE (t, id) > ('2026-01-01 00:00', (SELECT 0))",
            "1\n",
        ),
        (
            "SELECT (t, id) < ('2026-01-01 05:00:01', (SELECT 0)) FROM z",
            "t\n",
        ),
        (
            "SELECT count(*) FROM z WHERE (t, nextval('s3')) > ('2026-01-01 00:00', 0)",
            "1\n",
        ),
        (
            "SELECT (pg_catalog.pg_advisory_lock(1)::text, 1) > ('', 0)",
            "t\n",
        ),
        (
            "SELECT pg_advisory_unlock(1), pg_advisory_unlock(1)",
            "t|f\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// MySQL 9.7.4 reads a string against a number as a DOUBLE in each pair,
/// with one 1292 warning for `'1abc'`; a YEAR equal to a two-digit number
/// reads the number as a year, while an order comparison of two rows
/// compares the YEAR with the number as it is.
#[test]
fn a_mysql_row_comparison_reads_each_pair_as_mysql_does() {
    use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table m (v varchar(10), b int)");
    exec_ok(&mut s, "insert into m values ('1abc', 1), ('01', 1)");
    exec_ok(&mut s, "create table y (y year, b int)");
    exec_ok(&mut s, "insert into y values (2026, 1), (1999, 1)");
    for (sql, want) in [
        ("select count(*) from m where (v, b) = (1, 1)", "2"),
        ("select count(*) from m where (v, b) = (1, (select 1))", "2"),
        ("select count(*) from m where (v, b) > (0, (select 1))", "2"),
        (
            "select count(*) from m where (v, b) >= (1, (select 1))",
            "2",
        ),
        ("select count(*) from y where (y, b) = (26, 1)", "1"),
        (
            "select count(*) from y where (y, b) = (26, (select 1))",
            "1",
        ),
        (
            "select count(*) from y where (y, b) >= (26, (select 1))",
            "2",
        ),
        (
            "select count(*) from y where (y, b) < (26, (select 1))",
            "0",
        ),
    ] {
        assert_eq!(
            query_rows(&mut s, sql),
            [[Some(String::from(want))]],
            "{sql}"
        );
    }
    query_rows(&mut s, "select count(*) from m where (v, b) = (1, 1)");
    let warned = query_rows(&mut s, "show warnings");
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert_eq!(warned[0][1].as_deref(), Some("1292"), "{warned:?}");
}
