//! 9.2.0 — a parameterless SELECT over the extended protocol is refused
//! the tables and columns its role may not read, as the simple protocol
//! refuses it. A role logged in with no privilege on `t` read every row
//! of it with Parse/Bind/Execute (`SELECT a FROM t`, `SELECT * FROM c`
//! with only `a` granted) while the same text as a simple query was
//! refused. Expected values are PostgreSQL 18.6's for the same session.

use crate::e2e_drop_column_920::start;
use crate::e2e_pg_extended::{send_bind_text, send_execute, send_parse, send_sync};
use crate::e2e_table_locks_920::{ok, q, read_reply, unique_dir};
use std::net::TcpStream;

/// Parse, Bind and Execute with no parameters, unnamed, then Sync.
fn extended(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", &[]);
    send_execute(s, "");
    send_sync(s);
    read_reply(s).map_err(|(e, _)| e)
}

#[test]
fn an_extended_select_is_refused_what_the_role_may_not_read() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int)",
        "INSERT INTO t VALUES (1, 10), (2, 20)",
        "CREATE TABLE c (a int, b int)",
        "INSERT INTO c VALUES (3, 30)",
        "CREATE TABLE e (a int)",
        "CREATE TABLE r (owner text, v int)",
        "INSERT INTO r VALUES ('alice', 1), ('bob', 2)",
        "ALTER TABLE r ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON r USING (owner = current_user)",
        "CREATE ROLE alice LOGIN PASSWORD 'pw'",
        "GRANT SELECT (a) ON c TO alice",
        "GRANT SELECT ON e TO alice",
        "GRANT SELECT ON r TO alice",
    ] {
        ok(&mut s, sql);
    }
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut a = crate::e2e_scram_client::scram_login(&addr, "alice", "pw");
    assert_eq!(
        ok(&mut a, "SELECT current_user, session_user"),
        ["alice|alice"]
    );
    let denied = |t: &str| Err(format!("42501 permission denied for table {t}"));
    let cases: [(&str, Result<Vec<String>, String>); 10] = [
        ("SELECT a FROM t", denied("t")),
        ("SELECT a, b FROM t WHERE a > 0", denied("t")),
        ("SELECT a FROM t WHERE false", denied("t")),
        ("SELECT a FROM c", Ok(vec!["3".into()])),
        ("SELECT b FROM c", denied("c")),
        ("SELECT * FROM c", denied("c")),
        (
            "SELECT nosuch FROM e",
            Err("42703 column \"nosuch\" does not exist".into()),
        ),
        ("SELECT a FROM e", Ok(vec![])),
        ("SELECT v FROM r", Ok(vec!["1".into()])),
        ("SELECT t.a FROM c JOIN t ON t.a = c.a", denied("t")),
    ];
    for (sql, want) in cases {
        assert_eq!(q(&mut a, sql), want, "simple: {sql}");
        assert_eq!(extended(&mut a, sql), want, "extended: {sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}
