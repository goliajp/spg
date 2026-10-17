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
