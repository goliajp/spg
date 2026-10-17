//! 9.2.0 — the WAL and server-control refusals reach a client as PG 18.6
//! sends them: its own code, a hint where PG gives one, and no position,
//! since the name they cite is a value, not a word of the statement.

use crate::common;
use crate::e2e_pg_extended::{local_spawn, open, read_until_ready, send_query, unique_tmpdir};

/// The fields of the error `sql` draws, by their one-letter codes.
fn error_fields(s: &mut std::net::TcpStream, sql: &str) -> Vec<(u8, String)> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let err = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: no error"));
    let field = |f: &[u8]| (f[0], String::from_utf8_lossy(&f[1..]).into_owned());
    err.body
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(field)
        .collect()
}

#[test]
fn wal_refusals_carry_pg_s_code_and_no_position() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for (sql, code, hint) in [
        (
            "SELECT count(*) FROM pg_ls_replslotdir('nosuch')",
            "42704",
            None,
        ),
        ("SELECT * FROM pg_split_walfile_name('xyz')", "22023", None),
        (
            "SELECT pg_promote()",
            "55000",
            Some("Recovery control functions can only be executed during recovery."),
        ),
    ] {
        let fields = error_fields(&mut s, sql);
        let get = |c: u8| {
            fields
                .iter()
                .find(|(k, _)| *k == c)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get(b'C'), Some(code), "{sql}: {fields:?}");
        assert_eq!(get(b'P'), None, "{sql}: {fields:?}");
        assert_eq!(get(b'H'), hint, "{sql}: {fields:?}");
    }
}
