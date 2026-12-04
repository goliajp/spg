//! 9.2.0 — `public.t`, written so while the search path finds another `t`
//! first, is public's table for the columns a write names, its RETURNING,
//! its WHERE, and a locking read, as on PostgreSQL 18.6. A locking read
//! took the other table's columns (`column "a" does not exist` where the
//! other `t` has none) and kept the rows another session held as the other
//! table's, so SKIP LOCKED skipped nothing; another schema's view of the
//! name was locked through in its place. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, reconnect, start};
use crate::e2e_from_item_describe_wire_v7410::describe_and_run;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_written_public_table_is_publics_in_every_clause() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA xs",
        "CREATE TABLE public.xd (a int, b int)",
        "INSERT INTO public.xd VALUES (1, 10), (2, 20), (3, 30)",
        "CREATE TABLE xs.xd (z int)",
        "INSERT INTO xs.xd VALUES (100), (200), (300)",
        "CREATE TABLE public.xf (a int, b int)",
        "INSERT INTO public.xf VALUES (2, 20)",
        "CREATE TABLE xs.xf (b int, a int)",
        "INSERT INTO xs.xf VALUES (-1, -2)",
        "CREATE TABLE public.xp (a int, b int)",
        "CREATE TABLE public.xk () INHERITS (public.xp)",
        "INSERT INTO public.xp VALUES (1, 1)",
        "INSERT INTO public.xk VALUES (2, 2)",
        "CREATE TABLE xs.xp (z int)",
        "INSERT INTO xs.xp VALUES (50)",
        "CREATE TABLE public.xv (a int, b int)",
        "INSERT INTO public.xv VALUES (1, 10), (2, 20)",
        "CREATE TABLE xs.base (z int)",
        "INSERT INTO xs.base VALUES (7)",
        "CREATE VIEW xs.xv AS SELECT z FROM xs.base",
        "SET search_path = xs, public",
    ] {
        ok(&mut s, sql);
    }
    let runs: &[(&str, &[&str])] = &[
        (
            "INSERT INTO public.xf (a, b) VALUES (7, 700) RETURNING a, b",
            &["7|700"],
        ),
        (
            "UPDATE public.xf SET b = b + 1 WHERE a = 7 RETURNING a, b",
            &["7|701"],
        ),
        (
            "DELETE FROM public.xf WHERE a = 7 RETURNING a, b",
            &["7|701"],
        ),
        ("UPDATE public.xd SET b = b + 1 WHERE a = 3", &[]),
        ("SELECT * FROM public.xd WHERE a = 1 FOR UPDATE", &["1|10"]),
        ("SELECT * FROM public.xd WHERE a = 2 FOR SHARE", &["2|20"]),
        (
            "SELECT a FROM public.xd d WHERE d.a = 1 FOR UPDATE OF d",
            &["1"],
        ),
        (
            "SELECT xd.a FROM public.xd WHERE xd.a = 2 FOR UPDATE",
            &["2"],
        ),
        (
            "SELECT (SELECT b FROM public.xd WHERE a = 2 FOR UPDATE)",
            &["20"],
        ),
        (
            "WITH w AS (SELECT * FROM public.xd WHERE a = 1 FOR UPDATE) SELECT * FROM w",
            &["1|10"],
        ),
        (
            "SELECT * FROM public.xp WHERE a >= 1 ORDER BY a FOR UPDATE",
            &["1|1", "2|2"],
        ),
        (
            "UPDATE public.xp SET b = b + 1 WHERE a >= 1 RETURNING a, b",
            &["1|2", "2|3"],
        ),
        (
            "DELETE FROM public.xd WHERE a = 3 RETURNING a, b",
            &["3|31"],
        ),
        ("SELECT * FROM public.xv WHERE a = 1 FOR UPDATE", &["1|10"]),
        (
            "SELECT v.a FROM public.xv v JOIN (VALUES (1), (2)) w(a) ON w.a = v.a \
             ORDER BY 1 FOR UPDATE OF v",
            &["1", "2"],
        ),
        ("SELECT * FROM xs.xd ORDER BY z", &["100", "200", "300"]),
        ("SELECT * FROM xs.xf", &["-1|-2"]),
        ("SELECT * FROM xs.xp", &["50"]),
    ];
    for (sql, want) in runs {
        assert_eq!(ok(&mut s, sql), *want, "{sql}");
    }
    // the extended protocol binds and runs the same statements
    for (sql, want) in [
        ("SELECT a, b FROM public.xd WHERE a = $1 FOR UPDATE", "1"),
        (
            "UPDATE public.xf SET b = 0 WHERE a = $1 RETURNING a, b",
            "2",
        ),
        ("DELETE FROM public.xf WHERE a = $1 RETURNING a, b", "2"),
    ] {
        let p = if sql.starts_with("SELECT") { "1" } else { "2" };
        assert_eq!(describe_and_run(&mut s, sql, &[p]).rows, [want], "{sql}");
    }
    // a row this session holds is skipped, or refused, in public's table
    let mut other = reconnect(&dir);
    ok(&mut other, "SET search_path = xs, public");
    ok(&mut s, "BEGIN");
    ok(&mut s, "SELECT * FROM public.xd WHERE a = 1 FOR UPDATE");
    let sql = "SELECT a FROM public.xd ORDER BY a FOR UPDATE SKIP LOCKED";
    assert_eq!(ok(&mut other, sql), ["2"], "{sql}");
    let sql = "SELECT d.a FROM public.xd d JOIN (VALUES (1), (2), (3)) v(a) ON v.a = d.a \
               ORDER BY 1 FOR UPDATE OF d SKIP LOCKED";
    assert_eq!(ok(&mut other, sql), ["2"], "{sql}");
    let sql = "SELECT a FROM public.xd WHERE a = 1 FOR UPDATE NOWAIT";
    assert!(
        err(&mut other, sql).contains("could not obtain lock on row in relation \"xd\""),
        "{sql}"
    );
    ok(&mut s, "COMMIT");
    child.kill().unwrap();
    child.wait().unwrap();
}
