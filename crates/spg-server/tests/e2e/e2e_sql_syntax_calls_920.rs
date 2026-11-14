//! A call SQL writes in a syntax of its own (`POSITION(s IN t)`, `TRIM(…)`,
//! `SUBSTRING(… FROM … FOR …)`, `SUBSTRING(… SIMILAR … ESCAPE …)`,
//! `OVERLAY(… PLACING …)`, `IS NORMALIZED`, `NORMALIZE`, `AT TIME ZONE`) is written back in
//! that syntax, as PostgreSQL 18.6 writes it, and keeps its name: SPG wrote
//! the built-in it lowers onto, `strpos(a, 'b')` and the internal
//! `__substring_similar(…)`, which a PostgreSQL restore of the dump refuses.
//! A function whose name is a keyword is quoted (`"left"(a, 2)`), and
//! `position(t, s)` takes the string first, as PostgreSQL's function does.

use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const PLAIN: &str = " SELECT SUBSTRING(a FROM 1 FOR 2) AS s1,\n    \"substring\"(a, 'x.'::text) AS s2,\n    SUBSTRING(a SIMILAR 'x'::text ESCAPE '#'::text) AS s3,\n    SUBSTRING(a FROM 2 FOR n) AS s4,\n    SUBSTRING(b FROM 2 FOR 1) AS s5,\n    \"substring\"(a, 2, 1) AS s6,\n    substr(a, 2) AS s7,\n    TRIM(LEADING FROM a) AS t1,\n    TRIM(TRAILING 'x'::text FROM a) AS t2,\n    TRIM(BOTH FROM a) AS t3,\n    TRIM(BOTH 'x'::text FROM a) AS t4,\n    btrim(a, 'x'::text) AS t5,\n    TRIM(BOTH 'xy'::text FROM a) AS t6,\n    rtrim(a) AS t7,\n    OVERLAY(a PLACING 'z'::text FROM 2 FOR 3) AS o1,\n    OVERLAY(b PLACING '\\x00'::bytea FROM 1) AS o2,\n    NORMALIZE(a, NFKC) AS n1,\n    (a IS NFKD NORMALIZED) AS n2,\n    (NOT (a IS NORMALIZED)) AS n3,\n    is_normalized(a) AS n4,\n    POSITION(('\\x02'::bytea) IN (b)) AS p1,\n    \"position\"(a, 'b'::text) AS p2,\n    strpos(a, 'b'::text) AS p3,\n    (a IS DISTINCT FROM 'x'::text) AS d1,\n    (NOT (a IS DISTINCT FROM (n)::text)) AS d2\n   FROM tv;";
const PRETTY: &str = " SELECT SUBSTRING(a FROM 1 FOR 2) AS s1,\n    \"substring\"(a, 'x.'::text) AS s2,\n    SUBSTRING(a SIMILAR 'x'::text ESCAPE '#'::text) AS s3,\n    SUBSTRING(a FROM 2 FOR n) AS s4,\n    SUBSTRING(b FROM 2 FOR 1) AS s5,\n    \"substring\"(a, 2, 1) AS s6,\n    substr(a, 2) AS s7,\n    TRIM(LEADING FROM a) AS t1,\n    TRIM(TRAILING 'x'::text FROM a) AS t2,\n    TRIM(BOTH FROM a) AS t3,\n    TRIM(BOTH 'x'::text FROM a) AS t4,\n    btrim(a, 'x'::text) AS t5,\n    TRIM(BOTH 'xy'::text FROM a) AS t6,\n    rtrim(a) AS t7,\n    OVERLAY(a PLACING 'z'::text FROM 2 FOR 3) AS o1,\n    OVERLAY(b PLACING '\\x00'::bytea FROM 1) AS o2,\n    NORMALIZE(a, NFKC) AS n1,\n    (a IS NFKD NORMALIZED) AS n2,\n    NOT (a IS NORMALIZED) AS n3,\n    is_normalized(a) AS n4,\n    POSITION(('\\x02'::bytea) IN (b)) AS p1,\n    \"position\"(a, 'b'::text) AS p2,\n    strpos(a, 'b'::text) AS p3,\n    a IS DISTINCT FROM 'x'::text AS d1,\n    NOT a IS DISTINCT FROM n::text AS d2\n   FROM tv;";
const W_PLAIN: &str = " SELECT \"left\"(a, 2) AS l,\n    \"right\"(a, 2) AS r,\n    \"char\"(n) AS ch,\n    TRIM(BOTH FROM a) AS t,\n    TRIM(BOTH 'x'::text FROM a) AS t2,\n    POSITION(('1'::\"bit\") IN (bs)) AS pb,\n    NORMALIZE(a) AS nm,\n    NORMALIZE(a, NFD) AS nm2,\n    (NOT (a IS DISTINCT FROM 'q'::text)) AS d\n   FROM tv;";
const W_PRETTY: &str = " SELECT \"left\"(a, 2) AS l,\n    \"right\"(a, 2) AS r,\n    \"char\"(n) AS ch,\n    TRIM(BOTH FROM a) AS t,\n    TRIM(BOTH 'x'::text FROM a) AS t2,\n    POSITION(('1'::\"bit\") IN (bs)) AS pb,\n    NORMALIZE(a) AS nm,\n    NORMALIZE(a, NFD) AS nm2,\n    NOT a IS DISTINCT FROM 'q'::text AS d\n   FROM tv;";
const VZ: &str = " SELECT (t AT TIME ZONE 'UTC'::text) AS u,\n    (t AT TIME ZONE z) AS u2,\n    ((t AT TIME ZONE 'UTC'::text) AT TIME ZONE 'Asia/Tokyo'::text) AS u3\n   FROM tz;";

#[test]
fn a_call_in_sql_syntax_is_written_back_in_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table tv (a text, n int, b bytea, bs bit varying)",
        "create view v as select substring(a for 2) as s1, substring(a from 'x.') as s2, substring(a similar 'x' escape '#') as s3, substring(a from 2 for n) as s4, substring(b from 2 for 1) as s5, \"substring\"(a, 2, 1) as s6, substr(a, 2) as s7,  trim(leading from a) as t1, trim(trailing 'x' from a) as t2, trim(from a) as t3, trim('x' from a) as t4, btrim(a, 'x') as t5, trim(both from a, 'xy') as t6, rtrim(a) as t7,  overlay(a placing 'z' from 2 for 3) as o1, overlay(b placing '\\x00'::bytea from 1) as o2,  normalize(a, nfkc) as n1, a is nfkd normalized as n2, a is not normalized as n3, is_normalized(a) as n4,  position('\\x02'::bytea in b) as p1, pg_catalog.position(a, 'b') as p2, strpos(a, 'b') as p3,  a is distinct from 'x' as d1, a is not distinct from n::text as d2  from tv;",
        "create view w as select left(a, 2) as l, right(a, 2) as r, \"char\"(n) as ch, trim(a) as t, trim(a, 'x') as t2, position(B'1' in bs) as pb, normalize(a) as nm, normalize(a, nfd) as nm2, a is not distinct from 'q' as d from tv;",
        "create table tz (t timestamptz, z text)",
        "create view vz as select t at time zone 'UTC' as u, t at time zone z as u2, (t at time zone 'UTC') at time zone 'Asia/Tokyo' as u3 from tz",
    ] {
        ok(&mut s, sql);
    }
    // the stored text reads back to the same calls after a restart
    let child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            ("select pg_get_viewdef('v')", PLAIN),
            ("select pg_get_viewdef('v', true)", PRETTY),
            ("select pg_get_viewdef('w')", W_PLAIN),
            ("select pg_get_viewdef('w', true)", W_PRETTY),
            ("select pg_get_viewdef('vz', true)", VZ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn a_call_in_sql_syntax_keeps_its_name_and_its_arguments() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let names: Vec<String> = row_description(
        &mut s,
        "select position('b' in 'abc'), substring('abc' from 2), \
         substring('abc' similar 'a%' escape '#'), trim(both 'x' from 'xax'), \
         trim(leading from ' a'), overlay('abc' placing 'z' from 2), normalize('a'), \
         'a' is normalized",
    )
    .into_iter()
    .map(|(n, _)| n)
    .collect();
    assert_eq!(
        names,
        [
            "position",
            "substring",
            "substring",
            "btrim",
            "ltrim",
            "overlay",
            "normalize",
            "is_normalized"
        ]
    );
    for (sql, want) in [
        ("select pg_catalog.position('abc', 'b')", "2"),
        ("select position('b' in 'abc')", "2"),
        ("select position('\\x02'::bytea in '\\x0102'::bytea)", "2"),
        ("select position(B'11' in B'0110')", "2"),
        ("select position('' in 'abc')", "1"),
        ("select trim(both from 'xyax', 'xy')", "a"),
        ("select trim('xax', 'x')", "a"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select position(1 in 123)",
            "42883 function pg_catalog.position(integer, integer) does not exist",
        ),
        (
            "select strpos('\\x0102'::bytea, '\\x02'::bytea)",
            "42883 function strpos(bytea, bytea) does not exist",
        ),
        (
            "select trim(both from 5)",
            "42883 function pg_catalog.btrim(integer) does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
}

/// `COLLATION FOR (e)` is SQL's spelling of `pg_collation_for(e)`, read and
/// written back in it; SPG refused the syntax. Expectations are PostgreSQL
/// 18.6's.
#[test]
fn collation_for_is_read_and_written_back() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table cf (a text, b text collate \"C\", n int)",
    );
    ok(&mut s, "insert into cf values ('x', 'y', 1)");
    assert_eq!(
        one(
            &mut s,
            "select concat_ws('|', collation for (a), collation for (b), collation for ('x'), \
             collation for (a collate \"POSIX\")) from cf"
        ),
        "\"default\"|\"C\"|\"POSIX\""
    );
    ok(
        &mut s,
        "create view cfv as select collation for (a) as c from cf",
    );
    assert_eq!(
        one(&mut s, "select pg_get_viewdef('cfv'::regclass)"),
        " SELECT COLLATION FOR (a) AS c\n   FROM cf;"
    );
}
