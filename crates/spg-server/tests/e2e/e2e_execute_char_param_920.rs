//! 9.2.0 — a parameter declared `char(n)` keeps the whole string it is
//! bound to, as PostgreSQL 18.6 keeps no length on a parameter: the type
//! is `bpchar`. SPG dropped the length and cast to a bare `char`, which is
//! `char(1)`, so `EXECUTE p('ab')` compared `'a'` and matched no row.
//! Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_pg_extended::{
    PgMessage, cells, local_spawn, open, read_until_ready, send_bind_text, send_execute, send_msg,
    send_query, send_sync, unique_tmpdir,
};

fn rows(msgs: &[PgMessage]) -> String {
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        return format!("ERROR {}", String::from_utf8_lossy(&e.body));
    }
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            cells(&m.body)
                .into_iter()
                .map(|c| c.map_or_else(String::new, |b| String::from_utf8(b).unwrap()))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn simple(s: &mut TcpStream, sql: &str) -> String {
    send_query(s, sql);
    rows(&read_until_ready(s))
}

/// Parse `sql` with one parameter of type `oid`, bind `param` as text.
fn bound(s: &mut TcpStream, sql: &str, oid: u32, param: &str) -> String {
    let mut body = vec![0];
    body.extend_from_slice(sql.as_bytes());
    body.push(0);
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&oid.to_be_bytes());
    send_msg(s, b'P', &body);
    send_bind_text(s, "", "", &[param]);
    send_execute(s, "");
    send_sync(s);
    rows(&read_until_ready(s))
}

#[test]
fn a_char_parameter_keeps_the_whole_string() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE ci (k int, c char(5))",
        "INSERT INTO ci VALUES (1, 'ab'), (2, 'cd'), (3, 'ab   '), (4, 'abc')",
        "CREATE TABLE cl (k int, c char(5) COLLATE \"en_US.utf8\")",
        "INSERT INTO cl VALUES (1, 'ab'), (2, 'cd'), (3, 'ab   '), (4, 'abc')",
        "PREPARE p2(char(5)) AS SELECT count(*) FROM ci WHERE c = $1",
        "PREPARE l2(char(5)) AS SELECT count(*) FROM cl WHERE c = $1",
        "PREPARE p3(character(5)) AS SELECT count(*) FROM ci WHERE c = $1",
        "PREPARE p4(bpchar) AS SELECT count(*) FROM ci WHERE c = $1",
        "PREPARE p5(char) AS SELECT count(*) FROM ci WHERE c = $1",
        "PREPARE e1(char(2)) AS SELECT $1 || '|', length($1), octet_length($1), pg_typeof($1)",
        "PREPARE e2(char) AS SELECT $1 || '|', pg_typeof($1)",
        "PREPARE e5(char(5)[]) AS SELECT $1, pg_typeof($1)",
        "PREPARE e6(char(3)) AS INSERT INTO ci VALUES (9, $1)",
        "PREPARE e7(char(3)) AS SELECT count(*) FROM ci WHERE c = $1::text",
        "PREPARE e8(char(5)) AS SELECT count(*) FROM ci WHERE c IN ($1, 'zz')",
    ] {
        assert!(!simple(&mut s, sql).starts_with("ERROR"), "{sql}");
    }
    for (sql, want) in [
        ("EXECUTE p2('ab')", "2"),
        ("EXECUTE p2('ab  ')", "2"),
        ("EXECUTE p2('abc')", "1"),
        ("EXECUTE p2('cd')", "1"),
        ("EXECUTE l2('ab')", "2"),
        ("EXECUTE l2('ab  ')", "2"),
        ("EXECUTE p3('ab')", "2"),
        ("EXECUTE p4('ab')", "2"),
        ("EXECUTE p5('ab')", "2"),
        ("EXECUTE e1('abcdef')", "abcdef||6|6|character"),
        ("EXECUTE e1('a  ')", "a||1|3|character"),
        ("EXECUTE e2('abc')", "abc||character"),
        ("EXECUTE e5('{ab,abcdefg}')", "{ab,abcdefg}|character[]"),
        ("EXECUTE e7('ab ')", "2"),
        ("EXECUTE e8('ab')", "2"),
    ] {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    simple(&mut s, "EXECUTE e6('xy')");
    assert_eq!(
        simple(&mut s, "SELECT k, c || '|', length(c) FROM ci WHERE k = 9"),
        "9|xy||2"
    );
    // the same comparison through Bind, the parameter typed bpchar or untyped
    for (oid, param, want) in [(1042, "ab", "2"), (1042, "ab  ", "2"), (0, "ab", "2")] {
        let sql = "SELECT count(*) FROM ci WHERE c = $1 AND k <> 9";
        assert_eq!(bound(&mut s, sql, oid, param), want, "oid {oid} {param:?}");
        let sql = "SELECT count(*) FROM cl WHERE c = $1";
        assert_eq!(bound(&mut s, sql, oid, param), want, "oid {oid} {param:?}");
    }
}
