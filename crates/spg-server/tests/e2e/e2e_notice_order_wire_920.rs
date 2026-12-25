//! 9.2.0 — a notice reaches the client ahead of the row whose computing
//! raised it, as PostgreSQL 18.6 sends it, over the simple protocol and the
//! extended: SPG sent every row first and the notices after them.

use crate::common;
use crate::e2e_pg_extended::{
    local_spawn, open, read_until_ready, send_bind_text, send_execute, send_parse, send_query,
    send_sync, unique_tmpdir,
};

/// The kinds of the messages up to ReadyForQuery, its own left out.
fn kinds(s: &mut std::net::TcpStream) -> String {
    let msgs = read_until_ready(s);
    msgs.iter()
        .filter(|m| m.ty != b'Z')
        .map(|m| m.ty as char)
        .collect()
}

#[test]
fn a_notice_goes_ahead_of_the_row_it_was_raised_for() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE FUNCTION nf(i int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'row %', i; RETURN i; END $$",
        "CREATE TABLE nt (i int)",
        "INSERT INTO nt VALUES (1),(2),(3)",
    ] {
        send_query(&mut s, sql);
        kinds(&mut s);
    }
    // a sort computes every row first, so its notices all come first
    for (sql, simple, extended) in [
        ("SELECT nf(i) FROM nt", "TNDNDNDC", "12NDNDNDC"),
        ("SELECT nf(i) FROM nt ORDER BY 1", "TNNNDDDC", "12NNNDDDC"),
    ] {
        send_query(&mut s, sql);
        assert_eq!(kinds(&mut s), simple, "{sql}");
        send_parse(&mut s, "", sql);
        send_bind_text(&mut s, "", "", &[]);
        send_execute(&mut s, "");
        send_sync(&mut s);
        assert_eq!(kinds(&mut s), extended, "{sql}");
    }
}

#[test]
fn a_result_made_whole_first_still_sends_each_notice_ahead_of_its_row() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    send_query(
        &mut s,
        "CREATE FUNCTION nf(i int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'row %', i; RETURN i; END $$",
    );
    kinds(&mut s);
    // each sequence is what PostgreSQL 18.6 sends for the same statement
    for (sql, simple) in [
        ("SELECT nf(g) FROM generate_series(1,3) g", "TNDNDNDC"),
        ("SELECT nf(x) FROM (VALUES (1),(2),(3)) v(x)", "TNDNDNDC"),
        (
            "SELECT nf(x) FROM unnest(ARRAY[1,2,3,4,5]) x LIMIT 2",
            "TNDNDC",
        ),
        (
            "SELECT nf(g) FROM generate_series(1,5) g OFFSET 3",
            "TNNNNDNDC",
        ),
        (
            "SELECT nf(key::int) FROM jsonb_each_text('{\"1\":\"a\",\"2\":\"b\"}')",
            "TNDNDC",
        ),
        (
            "SELECT g, nf(g) FROM generate_series(1,4) g WHERE nf(g*10) % 20 = 0",
            "TNNNDNNNDC",
        ),
        (
            "SELECT g FROM generate_series(1,5) g WHERE nf(g) > 2 LIMIT 2",
            "TNNNDNDC",
        ),
        (
            "SELECT g FROM generate_series(1,3) g WHERE nf(g) > 0",
            "TNDNDNDC",
        ),
        (
            "SELECT nf(g), (SELECT 1) FROM generate_series(1,3) g",
            "TNDNDNDC",
        ),
        (
            "SELECT count(*) FROM (SELECT nf(g) FROM generate_series(1,3) g) s",
            "TNNNDC",
        ),
        (
            "SELECT * FROM (SELECT nf(g) FROM generate_series(1,3) g) s",
            "TNDNDNDC",
        ),
        (
            "SELECT * FROM (SELECT nf(g) FROM generate_series(1,3) g) s LIMIT 2",
            "TNDNDC",
        ),
        (
            "SELECT * FROM (SELECT nf(g) x FROM generate_series(1,3) g) s WHERE x > 1",
            "TNNDNDC",
        ),
        (
            "SELECT nf(g) FROM generate_series(1,2) g UNION ALL SELECT nf(9)",
            "TNDNDNDC",
        ),
        (
            "SELECT nf(g) FROM generate_series(1,2) g UNION ALL SELECT nf(9) LIMIT 2",
            "TNDNDC",
        ),
        (
            "SELECT nf(g) FROM generate_series(1,2) g UNION ALL \
             SELECT nf(x) FROM (VALUES (7),(8)) v(x) WHERE nf(x*10) > 0",
            "TNDNDNNDNNDC",
        ),
        (
            "SELECT count(*) FROM generate_series(1,2) g WHERE nf(g) > 0 UNION ALL SELECT nf(5)",
            "TNNDNDC",
        ),
        (
            "SELECT x FROM (SELECT nf(g) x FROM generate_series(1,2) g UNION ALL SELECT nf(9)) s",
            "TNDNDNDC",
        ),
        (
            "SELECT nf(g) FROM generate_series(1,2) g UNION SELECT nf(9)",
            "TNNNDDDC",
        ),
    ] {
        send_query(&mut s, sql);
        assert_eq!(kinds(&mut s), simple, "{sql}");
    }
    for (sql, extended) in [
        (
            "SELECT nf(g) FROM generate_series(1,5) g OFFSET 3",
            "12NNNNDNDC",
        ),
        (
            "SELECT nf(g), (SELECT 1) FROM generate_series(1,3) g",
            "12NDNDNDC",
        ),
        (
            "SELECT count(*) FROM (SELECT nf(g) FROM generate_series(1,3) g) s",
            "12NNNDC",
        ),
        (
            "SELECT nf(g) FROM generate_series(1,2) g UNION ALL SELECT nf(9)",
            "12NDNDNDC",
        ),
        (
            "SELECT * FROM (SELECT nf(g) x FROM generate_series(1,3) g) s WHERE x > 1",
            "12NNDNDC",
        ),
        (
            "SELECT g FROM generate_series(1,3) g WHERE nf(g) > 0",
            "12NDNDNDC",
        ),
    ] {
        send_parse(&mut s, "", sql);
        send_bind_text(&mut s, "", "", &[]);
        send_execute(&mut s, "");
        send_sync(&mut s);
        assert_eq!(kinds(&mut s), extended, "{sql}");
    }
}

#[test]
fn a_stored_table_streams_each_notice_ahead_of_its_row() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE FUNCTION nf(i int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'row %', i; RETURN i; END $$",
        "CREATE TABLE nt (i int)",
        "INSERT INTO nt SELECT generate_series(1,3)",
        "CREATE TABLE nu (i int PRIMARY KEY)",
        "INSERT INTO nu SELECT generate_series(1,3)",
    ] {
        send_query(&mut s, sql);
        kinds(&mut s);
    }
    // each sequence is what PostgreSQL 18.6 sends for the same statement
    for (sql, simple) in [
        (
            "SELECT * FROM (SELECT i FROM nt WHERE nf(i) > 0) s",
            "TNDNDNDC",
        ),
        (
            "SELECT nf(i) FROM nt WHERE i > 0 LIMIT 2 OFFSET 1",
            "TNNDNDC",
        ),
        (
            "SELECT nf(a.i) FROM nt a JOIN nu b ON a.i = b.i",
            "TNDNDNDC",
        ),
        (
            "SELECT nf(i) FROM nt UNION ALL SELECT nf(i) FROM nu",
            "TNDNDNDNDNDNDC",
        ),
        (
            "SELECT nf(i) FROM nt WHERE i IN (SELECT i FROM nu)",
            "TNDNDNDC",
        ),
        (
            "SELECT nf(i), (SELECT u.i FROM nu u WHERE u.i = nt.i) FROM nt",
            "TNDNDNDC",
        ),
        (
            "SELECT * FROM (SELECT i FROM nt WHERE nf(i) > 0) s LIMIT 2",
            "TNDNDC",
        ),
        (
            "SELECT * FROM (SELECT i FROM nt WHERE nf(i) > 0) s OFFSET 1",
            "TNNDNDC",
        ),
    ] {
        send_query(&mut s, sql);
        assert_eq!(kinds(&mut s), simple, "{sql}");
    }
    let sql = "SELECT nf(i), (SELECT u.i FROM nu u WHERE u.i = nt.i) FROM nt";
    send_parse(&mut s, "", sql);
    send_bind_text(&mut s, "", "", &[]);
    send_execute(&mut s, "");
    send_sync(&mut s);
    assert_eq!(kinds(&mut s), "12NDNDNDC", "{sql}");
    // a CTE's notices reached no one; PostgreSQL sends all three, after the
    // RowDescription
    for sql in [
        "WITH c AS (SELECT nf(i) x FROM nt) SELECT * FROM c",
        "SELECT nf(i) FROM nt FOR UPDATE",
        "SELECT nf(i) FROM nt FOR UPDATE; SELECT 1",
    ] {
        send_query(&mut s, sql);
        let got = kinds(&mut s);
        assert!(got.starts_with('T'), "{sql}: {got}");
        assert_eq!(got.matches('N').count(), 3, "{sql}: {got}");
    }
}

/// The streaming executor refuses a function that writes once it is called,
/// and the SELECT runs again from the start: what the first run raised is
/// not sent a second time, nor are the rows it sent.
#[test]
fn a_select_run_again_for_a_function_that_writes_sends_nothing_twice() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE nk (a int)",
        "CREATE TABLE nt (i int)",
        "INSERT INTO nt VALUES (1), (2)",
        "CREATE FUNCTION nf(i int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'read %', i; RETURN i; END $$",
        "CREATE FUNCTION nw(i int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'row %', i; INSERT INTO nk VALUES (i); RETURN i; END $$",
    ] {
        send_query(&mut s, sql);
        kinds(&mut s);
    }
    let mut got = String::new();
    for sql in [
        "SELECT nf(1), nw(3)",
        "SELECT CASE WHEN i = 2 THEN nw(i) ELSE 0 END FROM nt",
        "SELECT 1",
    ] {
        send_parse(&mut s, "", sql);
        send_bind_text(&mut s, "", "", &[]);
        send_execute(&mut s, "");
        send_sync(&mut s);
        got.push_str(&kinds(&mut s));
    }
    // of the second SELECT the client gets both rows once
    assert_eq!(got.replace('N', ""), "12DC12DDC12DC");
    let first = got.find("12DD").unwrap();
    assert_eq!(got[..first].matches('N').count(), 2, "{got}");
}
