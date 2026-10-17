//! 9.2.0 — `pg_config()` and the `pg_config` view answer PostgreSQL 18.6's
//! 23 names in its order; the view answered one row and the function NULL.
//! The version is SPG's own (`version()`), BINDIR is where the server's
//! binary is, and what an installation of PostgreSQL would name — its
//! directories, its C compiler and flags — SPG has none of.

use crate::common;
use crate::e2e_pg_extended::{
    cells, local_spawn, open, read_until_ready, send_query, unique_tmpdir,
};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    let text = |c: Option<Vec<u8>>| {
        c.map_or_else(String::new, |b| String::from_utf8_lossy(&b).into_owned())
    };
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            cells(&m.body)
                .into_iter()
                .map(text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn pg_config_answers_pg_s_names_in_its_order() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    // PostgreSQL 18.6's names, in the order its pg_config() answers them
    let names = [
        "BINDIR",
        "DOCDIR",
        "HTMLDIR",
        "INCLUDEDIR",
        "PKGINCLUDEDIR",
        "INCLUDEDIR-SERVER",
        "LIBDIR",
        "PKGLIBDIR",
        "LOCALEDIR",
        "MANDIR",
        "SHAREDIR",
        "SYSCONFDIR",
        "PGXS",
        "CONFIGURE",
        "CC",
        "CPPFLAGS",
        "CFLAGS",
        "CFLAGS_SL",
        "LDFLAGS",
        "LDFLAGS_EX",
        "LDFLAGS_SL",
        "LIBS",
        "VERSION",
    ];
    assert_eq!(rows(&mut s, "SELECT name FROM pg_config()"), names);
    assert_eq!(rows(&mut s, "SELECT name FROM pg_config"), names);
    let version = rows(&mut s, "SELECT version()");
    assert_eq!(
        rows(
            &mut s,
            "SELECT setting FROM pg_config WHERE name = 'VERSION'"
        ),
        version
    );
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_spg-server"));
    let bin = std::fs::canonicalize(bin).unwrap();
    let reported = rows(
        &mut s,
        "SELECT setting FROM pg_config WHERE name = 'BINDIR'",
    );
    assert_eq!(
        std::fs::canonicalize(&reported[0]).unwrap(),
        bin.parent().unwrap()
    );
    assert_eq!(
        rows(&mut s, "SELECT count(*) FROM pg_config WHERE setting = ''"),
        ["21"]
    );
}
