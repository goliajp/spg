//! Write skew between two SERIALIZABLE transactions is refused wherever
//! the tables live and however the statements name them.
//!
//! Each transaction reads the table the other writes, then writes its
//! own. PostgreSQL 18.6 commits the first and refuses the second with
//! 40001, leaving the second table empty. The check compared the names
//! the reads were written with against the keys the writes were stored
//! under, so a table in a database CREATE DATABASE made, in a schema
//! other than `public`, named `public.t`, or read through a view never
//! matched, and both transactions committed.

use std::net::TcpStream;
use std::sync::{Arc, Barrier};

use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{err_detail, ok, q, spawn, unique_dir};

struct Case<'a> {
    db: Option<&'a str>,
    /// run on each session before its transaction
    prelude: &'a [&'a str],
    a_reads: &'a str,
    b_reads: &'a str,
    a_writes: &'a str,
    b_writes: &'a str,
    /// rows of the table A writes, then of the table B writes
    count: &'a str,
}

fn open(addr: &str, case: &Case) -> TcpStream {
    let mut s = login(addr, case.db).unwrap();
    for sql in case.prelude {
        ok(&mut s, sql);
    }
    s
}

fn both_open(addr: &str, case: &Case) -> (TcpStream, TcpStream) {
    let (mut a, mut b) = (open(addr, case), open(addr, case));
    ok(&mut a, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    ok(&mut b, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    assert_eq!(one(&mut a, case.a_reads), "0");
    assert_eq!(one(&mut b, case.b_reads), "0");
    ok(&mut a, case.a_writes);
    ok(&mut b, case.b_writes);
    (a, b)
}

fn run(addr: &str, setup: &mut TcpStream, case: &Case, clear: &[&str]) {
    // one after the other: the first committer wins, the second is refused
    let (mut a, mut b) = both_open(addr, case);
    ok(&mut a, "COMMIT");
    let (second, detail) = err_detail(&mut b, "COMMIT");
    assert!(second.starts_with("40001 "), "{second}");
    // the relation as a client writes it, not its storage key
    assert!(detail.starts_with("Reason code: "), "{detail}");
    assert!(!detail.contains("\\0"), "{detail}");
    assert_eq!(one(setup, case.count), "1|0");

    // both at once, from two threads: exactly one of them commits
    for round in 0..5 {
        for sql in clear {
            ok(setup, sql);
        }
        let (a, b) = both_open(addr, case);
        let start = Arc::new(Barrier::new(2));
        let commits: Vec<_> = [a, b]
            .into_iter()
            .map(|mut s| {
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    q(&mut s, "COMMIT").err()
                })
            })
            .collect();
        let errs: Vec<Option<String>> = commits.into_iter().map(|t| t.join().unwrap()).collect();
        let refused = (errs.iter().flatten())
            .filter(|e| e.starts_with("40001 "))
            .count();
        assert_eq!(refused, 1, "round {round}: {errs:?}");
        let counts = one(setup, case.count);
        assert!(
            counts == "1|0" || counts == "0|1",
            "round {round}: {counts}"
        );
    }
}

#[test]
fn write_skew_in_a_created_database_aborts_one() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut admin = login(&addr, None).unwrap();
    ok(&mut admin, "CREATE TABLE keep (i int)");
    ok(&mut admin, "CREATE DATABASE ssi_other");
    let case = Case {
        db: Some("ssi_other"),
        prelude: &[],
        a_reads: "SELECT count(*) FROM wb",
        b_reads: "SELECT count(*) FROM wa",
        a_writes: "INSERT INTO wa VALUES (1)",
        b_writes: "INSERT INTO wb VALUES (1)",
        count: "SELECT (SELECT count(*) FROM wa), (SELECT count(*) FROM wb)",
    };
    let mut setup = open(&addr, &case);
    ok(&mut setup, "CREATE TABLE wa (i int)");
    ok(&mut setup, "CREATE TABLE wb (i int)");
    run(
        &addr,
        &mut setup,
        &case,
        &["DELETE FROM wa", "DELETE FROM wb"],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn write_skew_in_another_schema_aborts_one() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let case = Case {
        db: None,
        prelude: &["SET search_path = ws"],
        a_reads: "SELECT count(*) FROM wb",
        b_reads: "SELECT count(*) FROM wa",
        a_writes: "INSERT INTO wa VALUES (1)",
        b_writes: "INSERT INTO wb VALUES (1)",
        count: "SELECT (SELECT count(*) FROM wa), (SELECT count(*) FROM wb)",
    };
    let mut setup = login(&addr, None).unwrap();
    ok(&mut setup, "CREATE SCHEMA ws");
    ok(&mut setup, "CREATE TABLE ws.wa (i int)");
    ok(&mut setup, "CREATE TABLE ws.wb (i int)");
    ok(&mut setup, "SET search_path = ws");
    run(
        &addr,
        &mut setup,
        &case,
        &["DELETE FROM wa", "DELETE FROM wb"],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn write_skew_read_through_views_aborts_one() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let case = Case {
        db: None,
        prelude: &[],
        a_reads: "SELECT count(*) FROM vb",
        b_reads: "SELECT count(*) FROM wa",
        a_writes: "INSERT INTO va VALUES (1)",
        b_writes: "INSERT INTO wb VALUES (1)",
        count: "SELECT (SELECT count(*) FROM wa), (SELECT count(*) FROM wb)",
    };
    let mut setup = login(&addr, None).unwrap();
    ok(&mut setup, "CREATE TABLE wa (i int)");
    ok(&mut setup, "CREATE TABLE wb (i int)");
    ok(&mut setup, "CREATE VIEW va AS SELECT i FROM wa");
    // A reads through a view over a view and B writes the table itself:
    // the read reaches the table two levels down
    ok(&mut setup, "CREATE VIEW vb0 AS SELECT i FROM wb");
    ok(&mut setup, "CREATE VIEW vb AS SELECT i FROM vb0");
    run(
        &addr,
        &mut setup,
        &case,
        &["DELETE FROM wa", "DELETE FROM wb"],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn write_skew_on_schema_qualified_names_aborts_one() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let case = Case {
        db: None,
        prelude: &[],
        a_reads: "SELECT count(*) FROM public.wb",
        b_reads: "SELECT count(*) FROM public.wa",
        a_writes: "INSERT INTO wa VALUES (1)",
        b_writes: "INSERT INTO wb VALUES (1)",
        count: "SELECT (SELECT count(*) FROM wa), (SELECT count(*) FROM wb)",
    };
    let mut setup = login(&addr, None).unwrap();
    ok(&mut setup, "CREATE TABLE wa (i int)");
    ok(&mut setup, "CREATE TABLE wb (i int)");
    run(
        &addr,
        &mut setup,
        &case,
        &["DELETE FROM wa", "DELETE FROM wb"],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A reads `wb` in a subquery, in the statement that writes or in one of
/// its own, B reads what A writes and commits first: A's COMMIT is refused.
#[test]
fn a_table_read_in_a_subquery_counts_as_read() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut setup = login(&addr, None).unwrap();
    for t in ["wa", "wb", "wc"] {
        ok(&mut setup, &format!("CREATE TABLE {t} (i int)"));
    }
    let write = "INSERT INTO wa VALUES (1)";
    for (reads, writes) in [
        ("SELECT 1 WHERE EXISTS (SELECT FROM wb)", write),
        ("SELECT (SELECT count(*) FROM wb)", write),
        ("SELECT 1 WHERE 5 IN (SELECT i FROM wb)", write),
        (
            "SELECT 1",
            "INSERT INTO wa SELECT 1 WHERE (SELECT count(*) FROM wb) = 0",
        ),
        (
            "SELECT 1",
            "INSERT INTO wa VALUES ((SELECT count(*) FROM wb)::int)",
        ),
        (
            "SELECT 1",
            "WITH x AS (SELECT count(*) c FROM wb) INSERT INTO wa SELECT c::int FROM x",
        ),
        (
            "SELECT 1",
            "UPDATE wc SET i = 2 WHERE NOT EXISTS (SELECT FROM wb)",
        ),
        (
            "SELECT 1",
            "DELETE FROM wc WHERE NOT EXISTS (SELECT FROM wb)",
        ),
        (
            "SELECT 1",
            "MERGE INTO wc USING (SELECT count(*) c FROM wb) x ON wc.i = x.c + 1 \
             WHEN MATCHED THEN DELETE",
        ),
    ] {
        ok(&mut setup, "TRUNCATE wa, wb, wc");
        ok(&mut setup, "INSERT INTO wc VALUES (1)");
        let (mut a, mut b) = (login(&addr, None).unwrap(), login(&addr, None).unwrap());
        ok(&mut a, "BEGIN ISOLATION LEVEL SERIALIZABLE");
        ok(&mut b, "BEGIN ISOLATION LEVEL SERIALIZABLE");
        ok(&mut a, reads);
        assert_eq!(one(&mut b, "SELECT count(*) FROM wa"), "0");
        assert_eq!(one(&mut b, "SELECT count(*) FROM wc"), "1");
        ok(&mut a, writes);
        ok(&mut b, "INSERT INTO wb VALUES (7)");
        ok(&mut b, "COMMIT");
        let refused = q(&mut a, "COMMIT").expect_err(&format!("{reads}; {writes}"));
        assert!(
            refused.starts_with("40001 "),
            "{reads}; {writes}: {refused}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A reads by `reads`, B reads what A writes, B writes and commits `b_writes`:
/// what A's COMMIT then says.
fn ends(
    addr: &str,
    path: &str,
    (begin, reads, b_writes): (&str, &str, &str),
) -> Result<(), String> {
    let (mut a, mut b) = (login(addr, None).unwrap(), login(addr, None).unwrap());
    for c in [&mut a, &mut b] {
        ok(c, &format!("SET search_path = {path}"));
        ok(c, "BEGIN");
    }
    ok(&mut a, begin);
    ok(&mut b, "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE");
    ok(&mut a, reads);
    ok(&mut b, "SELECT count(*) FROM public.wa");
    ok(&mut a, "INSERT INTO public.wa VALUES (1)");
    ok(&mut b, b_writes);
    ok(&mut b, "COMMIT");
    q(&mut a, "COMMIT").map(drop)
}

/// The table a read means is the one its name reaches: a schema written out,
/// a view ahead of a table on the path, a WITH query of a table's name.
#[test]
fn a_read_counts_for_the_relation_its_name_means() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut setup = login(&addr, None).unwrap();
    for sql in [
        "CREATE SCHEMA ws",
        "CREATE TABLE public.wa (i int)",
        "CREATE TABLE public.wb (i int)",
        "CREATE TABLE ws.wb (i int)",
        "CREATE TABLE public.vt (i int)",
        "CREATE TABLE ws.base (i int)",
        "CREATE VIEW ws.vt AS SELECT i FROM ws.base",
        "CREATE VIEW ws.vl AS SELECT DISTINCT ON ((SELECT max(i) FROM ws.base)) 1 AS i \
         FROM generate_series(1, 2)",
    ] {
        ok(&mut setup, sql);
    }
    const SER: &str = "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE";
    let refused = [
        (
            "SELECT count(*) FROM public.wb",
            "INSERT INTO public.wb VALUES (7)",
        ),
        ("SELECT count(*) FROM wb", "INSERT INTO ws.wb VALUES (7)"),
        ("SELECT count(*) FROM vt", "INSERT INTO ws.base VALUES (7)"),
        ("SELECT count(*) FROM vl", "INSERT INTO ws.base VALUES (7)"),
        (
            "SELECT 1 FROM generate_series(1, 2) LIMIT (SELECT count(*) FROM ws.base)",
            "INSERT INTO ws.base VALUES (7)",
        ),
        (
            "SELECT 1 WHERE (SELECT max(i) FROM public.wb) IS NULL",
            "INSERT INTO public.wb VALUES (7)",
        ),
        (
            "SELECT * FROM unnest(ARRAY(SELECT i FROM public.wb))",
            "INSERT INTO public.wb VALUES (7)",
        ),
        (
            "WITH d AS (DELETE FROM public.wb WHERE i = 70 RETURNING i) SELECT count(*) FROM d",
            "INSERT INTO public.wb VALUES (7)",
        ),
        (
            "WITH wb AS (SELECT * FROM wb) SELECT count(*) FROM wb",
            "INSERT INTO ws.wb VALUES (7)",
        ),
        (
            "UPDATE public.wb SET i = 8 WHERE i = 70",
            "INSERT INTO public.wb VALUES (70)",
        ),
        (
            "DELETE FROM public.wb WHERE i = 70",
            "INSERT INTO public.wb VALUES (70)",
        ),
        (
            "MERGE INTO public.wb USING (VALUES (70)) q (n) ON i = n WHEN MATCHED THEN DELETE",
            "INSERT INTO public.wb VALUES (70)",
        ),
        (
            "WITH wb AS (SELECT 1) SELECT count(*) FROM public.wb",
            "INSERT INTO public.wb VALUES (7)",
        ),
    ];
    for (reads, writes) in refused {
        let end = ends(&addr, "ws, public", (SER, reads, writes));
        assert!(
            end.as_ref().is_err_and(|e| e.starts_with("40001 ")),
            "{reads}; {writes}: {end:?}"
        );
    }
    let committed = [
        (
            SER,
            "SELECT count(*) FROM public.wb",
            "INSERT INTO ws.wb VALUES (7)",
        ),
        (
            SER,
            "SELECT count(*) FROM vt",
            "INSERT INTO public.vt VALUES (7)",
        ),
        (
            SER,
            "WITH wb AS (SELECT 1) SELECT * FROM wb",
            "INSERT INTO ws.wb VALUES (7)",
        ),
        (
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ",
            "SELECT count(*) FROM public.wb",
            "INSERT INTO public.wb VALUES (7)",
        ),
    ];
    for case in committed {
        assert_eq!(ends(&addr, "ws, public", case), Ok(()), "{case:?}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A mode a transaction may still set after its reads does not make it
/// forget them.
#[test]
fn set_transaction_read_only_keeps_the_reads() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut a = login(&addr, None).unwrap();
    let mut b = login(&addr, None).unwrap();
    ok(&mut a, "CREATE TABLE wa (i int)");
    ok(&mut a, "CREATE TABLE wb (i int)");
    for c in [&mut a, &mut b] {
        ok(c, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    }
    ok(&mut a, "SELECT count(*) FROM wb");
    ok(&mut a, "INSERT INTO wa VALUES (1)");
    ok(&mut b, "SELECT count(*) FROM wa");
    ok(&mut b, "INSERT INTO wb VALUES (1)");
    ok(&mut b, "COMMIT");
    ok(&mut a, "SET TRANSACTION READ ONLY");
    let end = q(&mut a, "COMMIT").map(drop);
    assert!(
        end.as_ref().is_err_and(|e| e.starts_with("40001 ")),
        "{end:?}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
