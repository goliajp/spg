//! 9.2.0 — a user `RETURNS SETOF` function in the target list of an
//! aggregate query expands after aggregation, as a built-in set-returning
//! function does (PostgreSQL 18.6): `SELECT f(max(x)) FROM t` is as many
//! rows as `f` returns, not one row holding NULL, and a PL/pgSQL `RETURN
//! QUERY` body runs as the set it is. Its column is of the set's element
//! type, and WHERE or HAVING refuse it under the call.

use crate::common;
use crate::e2e_pg_extended::{open, read_until_ready, send_query};
use crate::e2e_table_locks_920::{ok, q, spawn, unique_dir};
use crate::e2e_zone_name_position_920::error;

const SETUP: &[&str] = &[
    "CREATE FUNCTION s_sql(n int) RETURNS SETOF int LANGUAGE sql AS \
     $$ SELECT generate_series(1, n) $$",
    "CREATE FUNCTION s_pl(n int) RETURNS SETOF int LANGUAGE plpgsql AS \
     $$ BEGIN RETURN QUERY SELECT generate_series(1, n); END $$",
    "CREATE TABLE st (g int, x int)",
    "INSERT INTO st VALUES (1,1),(1,2),(2,3)",
];

/// The type OID of the first column `sql` describes.
fn first_type_oid(s: &mut std::net::TcpStream, sql: &str) -> u32 {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let desc = msgs.iter().find(|m| m.ty == b'T').expect("RowDescription");
    let name_end = 2 + desc.body[2..].iter().position(|b| *b == 0).unwrap();
    let at = name_end + 1 + 4 + 2;
    u32::from_be_bytes(desc.body[at..at + 4].try_into().unwrap())
}

#[test]
fn a_user_set_expands_after_aggregation() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    let cases: &[(&str, &[&str])] = &[
        ("SELECT s_sql(max(x)) FROM st", &["1", "2", "3"]),
        ("SELECT s_pl(max(x)) FROM st", &["1", "2", "3"]),
        ("SELECT count(*), s_sql(2) FROM st", &["3|1", "3|2"]),
        ("SELECT max(x), s_pl(2) FROM st", &["3|1", "3|2"]),
        (
            "SELECT g, s_sql(count(*)::int) FROM st GROUP BY g ORDER BY 1, 2",
            &["1|1", "1|2", "2|1"],
        ),
        (
            "SELECT g, s_pl(count(*)::int) FROM st GROUP BY g ORDER BY 1, 2",
            &["1|1", "1|2", "2|1"],
        ),
        (
            "SELECT g, sum(x), s_sql(2) FROM st GROUP BY g ORDER BY 1, 3",
            &["1|3|1", "1|3|2", "2|3|1", "2|3|2"],
        ),
        // in lockstep with a built-in set and with each other
        (
            "SELECT count(*), s_sql(2), generate_series(1, 3) FROM st",
            &["3|1|1", "3|2|2", "3|NULL|3"],
        ),
        (
            "SELECT count(*), s_sql(2), s_pl(3) FROM st",
            &["3|1|1", "3|2|2", "3|NULL|3"],
        ),
        ("SELECT s_sql(max(x)) + 1 FROM st", &["2", "3", "4"]),
        (
            "SELECT s_sql(max(x)) AS v FROM st ORDER BY v DESC",
            &["3", "2", "1"],
        ),
        (
            "SELECT count(*) FROM (SELECT s_sql(max(x)) FROM st) q",
            &["3"],
        ),
        (
            "SELECT count(*) FROM (SELECT count(*), s_sql(2) FROM st) q",
            &["2"],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(ok(&mut s, sql), *want, "{sql}");
    }
    // the column is of the set's element type, int4
    for sql in [
        "SELECT s_sql(3)",
        "SELECT s_pl(3)",
        "SELECT s_sql(max(x)) FROM st",
    ] {
        assert_eq!(first_type_oid(&mut s, sql), 23, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "SELECT pg_typeof(s_sql(2))"),
        ["integer", "integer"]
    );
}

#[test]
fn a_set_in_where_or_having_is_refused_under_the_call() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    for (sql, clause, call) in [
        (
            "SELECT max(x) FROM st HAVING s_sql(1) IS NOT NULL",
            "HAVING",
            "s_sql(1)",
        ),
        (
            "SELECT max(x) FROM st HAVING count(*) > 0 AND s_pl(1) IS NOT NULL",
            "HAVING",
            "s_pl(1)",
        ),
        (
            "SELECT max(x) FROM st HAVING generate_series(1, 2) > 0",
            "HAVING",
            "generate_series",
        ),
        (
            "SELECT s_sql(1), max(x) FROM st WHERE s_sql(1) IS NOT NULL",
            "WHERE",
            "s_sql(1) IS",
        ),
    ] {
        let msg = format!("set-returning functions are not allowed in {clause}");
        assert_eq!(q(&mut s, sql), Err(format!("0A000 {msg}")), "{sql}");
        assert_eq!(
            error(&mut s, sql),
            (msg, Some(sql.find(call).unwrap() + 1)),
            "{sql}"
        );
    }
    // a set in a subquery of the clause is that subquery's own
    assert_eq!(
        ok(
            &mut s,
            "SELECT max(x) FROM st HAVING max(x) IN (SELECT s_sql(3))"
        ),
        ["3"]
    );
}

/// Where a set lands: an ORDER BY position names the output column at that
/// position, though two share a name; a user call is a set by the overload
/// its arguments' types reach, not by any overload of its name; a built-in
/// returning one record is no set; a window is computed before the sets
/// expand, so each expanded row carries its input row's window value.
#[test]
fn a_set_is_judged_by_its_overload_and_sorted_by_position() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);
    for sql in SETUP.iter().copied().chain([
        "CREATE FUNCTION s_rev(n int) RETURNS SETOF int LANGUAGE sql AS \
         $$ SELECT generate_series(n, 1, -1) $$",
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS $$ SELECT $1 $$",
        "CREATE FUNCTION f(text) RETURNS SETOF int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE SEQUENCE sq",
    ]) {
        ok(&mut s, sql);
    }
    let by_position = ["3|3|1", "3|2|2", "3|1|3"];
    let cases: &[(&str, &[&str])] = &[
        // by position
        (
            "SELECT count(*), s_sql(3), s_rev(3) FROM st ORDER BY 3",
            &by_position,
        ),
        (
            "SELECT count(*), s_sql(3) AS a, s_rev(3) AS a FROM st ORDER BY 3",
            &by_position,
        ),
        (
            "SELECT count(*), generate_series(1, 3), generate_series(3, 1, -1) FROM st ORDER BY 3",
            &by_position,
        ),
        (
            "SELECT count(*), generate_series(1, 3) AS a, generate_series(3, 1, -1) AS a \
             FROM st ORDER BY 3",
            &by_position,
        ),
        (
            "SELECT generate_series(1, 3) AS a, generate_series(3, 1, -1) AS a \
             FROM st WHERE x = 1 ORDER BY 2",
            &["3|1", "2|2", "1|3"],
        ),
        // by overload
        (
            "SELECT x FROM st WHERE f(x) > 0 ORDER BY 1",
            &["1", "2", "3"],
        ),
        (
            "SELECT count(*) FROM st HAVING f(count(*)::int) > 0",
            &["3"],
        ),
        ("SELECT x, f(x) FROM st ORDER BY 1", &["1|1", "2|2", "3|3"]),
        ("SELECT count(*), f(2) FROM st", &["3|2"]),
        (
            "SELECT coalesce(f(x), 0) FROM st ORDER BY 1",
            &["1", "2", "3"],
        ),
        ("SELECT x FROM st ORDER BY 1 LIMIT f(2)", &["1", "2"]),
        // one record
        (
            "SELECT 1 WHERE (pg_get_sequence_data('sq'::regclass)).is_called",
            &[],
        ),
        (
            "SELECT count(*) FROM st WHERE (pg_get_sequence_data('sq'::regclass)).last_value IS NOT NULL",
            &["3"],
        ),
        (
            "SELECT 1 WHERE (pg_split_walfile_name('000000010000000100000002')).segment_number > 0",
            &["1"],
        ),
        // windows first
        (
            "SELECT count(*), s_sql(3), row_number() OVER () FROM st",
            &["3|1|1", "3|2|1", "3|3|1"],
        ),
        (
            "SELECT g, sum(x), s_sql(2), sum(sum(x)) OVER () FROM st GROUP BY g ORDER BY 1, 3",
            &["1|3|1|6", "1|3|2|6", "2|3|1|6", "2|3|2|6"],
        ),
        (
            "SELECT g, generate_series(1, 2), sum(count(*)) OVER (ORDER BY g) FROM st GROUP BY g ORDER BY 1, 2",
            &["1|1|2", "1|2|2", "2|1|3", "2|2|3"],
        ),
        (
            "SELECT row_number() OVER (ORDER BY x), s_pl(2) FROM st ORDER BY 1, 2",
            &["1|1", "1|2", "2|1", "2|2", "3|1", "3|2"],
        ),
        // a wildcard is the input's columns, the window values not among them
        (
            "SELECT *, s_sql(2), row_number() OVER () FROM st ORDER BY 1, 2, 3",
            &[
                "1|1|1|1", "1|1|2|1", "1|2|1|2", "1|2|2|2", "2|3|1|3", "2|3|2|3",
            ],
        ),
        (
            "SELECT st.*, generate_series(1, 2), row_number() OVER () FROM st ORDER BY 1, 2, 3",
            &[
                "1|1|1|1", "1|1|2|1", "1|2|1|2", "1|2|2|2", "2|3|1|3", "2|3|2|3",
            ],
        ),
        // distinct over the expanded rows
        (
            "SELECT DISTINCT s_sql(2), count(*) FROM st GROUP BY g ORDER BY 1, 2",
            &["1|1", "1|2", "2|1", "2|2"],
        ),
        (
            "SELECT DISTINCT s_sql(2), rank() OVER (ORDER BY g) FROM st ORDER BY 1, 2",
            &["1|1", "1|3", "2|1", "2|3"],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(ok(&mut s, sql), *want, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "UPDATE st SET x = x WHERE f(x) > 0"),
        Vec::<String>::new()
    );
    assert_eq!(
        ok(&mut s, "UPDATE st SET x = f(x) WHERE x > 100"),
        Vec::<String>::new()
    );
    for sql in [
        "SELECT x FROM st WHERE f('a'::text) > 0",
        "SELECT x FROM st WHERE f('a') > 0",
        "SELECT x FROM st WHERE f(NULL) > 0",
        // a scan with no aggregate streams past the executor's own gate
        "SELECT x FROM st WHERE s_sql(1) IS NOT NULL",
        "SELECT x FROM st WHERE generate_series(1, 2) > 0",
    ] {
        let want = "0A000 set-returning functions are not allowed in WHERE";
        assert_eq!(q(&mut s, sql), Err(want.to_string()), "{sql}");
    }
    // a call no overload takes does not exist, before it could be a set
    for (sql, ty) in [
        ("SELECT x FROM st WHERE f(1.5) > 0", "numeric"),
        ("SELECT x FROM st WHERE f(x::bigint) > 0", "bigint"),
    ] {
        let want = format!("42883 function f({ty}) does not exist");
        assert_eq!(q(&mut s, sql), Err(want), "{sql}");
    }
}
