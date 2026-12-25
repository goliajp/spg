//! 9.2.0 — a table a user makes in `information_schema` is read back over
//! the extended protocol too. The parser names `information_schema.ct` as
//! the system view of that name, and Parse answered `meta view
//! "__spg_info_ct" is not yet materialisable` where PostgreSQL 18.6 returns
//! the row, in the datadir's own database and in one made by CREATE
//! DATABASE.

use crate::common;
use crate::e2e_database_names_920::login;
use crate::e2e_pg_extended::{
    PgMessage, local_spawn, open, read_until_ready, send_bind_text, send_execute, send_parse,
    send_query, send_sync, unique_tmpdir,
};

fn simple(s: &mut std::net::TcpStream, sql: &str) {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
}

fn bound(s: &mut std::net::TcpStream, sql: &str, param: &str) -> Vec<PgMessage> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", &[param]);
    send_execute(s, "");
    send_sync(s);
    read_until_ready(s)
}

#[test]
fn a_user_table_in_information_schema_is_read_over_the_extended_protocol() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.as_ref().unwrap();
    simple(&mut open(addr), "CREATE DATABASE x1");
    for database in ["postgres", "x1"] {
        let mut s = login(addr, Some(database)).unwrap();
        simple(&mut s, "CREATE TABLE information_schema.ct (a int)");
        simple(&mut s, "INSERT INTO information_schema.ct VALUES (1), (2)");
        let msgs = bound(
            &mut s,
            "SELECT a FROM information_schema.ct WHERE a = $1",
            "1",
        );
        let err = msgs.iter().find(|m| m.ty == b'E');
        assert!(
            err.is_none(),
            "{database}: {}",
            String::from_utf8_lossy(&err.unwrap().body)
        );
        let data: Vec<&PgMessage> = msgs.iter().filter(|m| m.ty == b'D').collect();
        assert_eq!(data.len(), 1, "{database}");
    }
}
