//! A constant is computed when the statement is planned, wherever it
//! stands: over the extended protocol and at EXECUTE, where a parameter's
//! value is a constant too, and in a LATERAL query or a FROM query nested in
//! a subquery, before any outer row is substituted in. A value bound to a
//! parameter no one declared takes the type its place gives it. Expected
//! values are PostgreSQL 18.6's.

use super::refused;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::field;
use crate::e2e_pg_extended::{cells, read_until_ready, send_execute, send_msg, send_sync};
use crate::e2e_table_locks_920::{ok, unique_dir};

const ZERO: &str = "division by zero";

fn tables(s: &mut std::net::TcpStream) {
    for sql in [
        "CREATE TABLE t (x int, v text)",
        "INSERT INTO t VALUES (1, 'abc'), (2, '2020-01-01')",
        "CREATE TABLE te (x int)",
        "CREATE TABLE u (x int, d date)",
        "INSERT INTO u VALUES (5, '2020-01-01')",
        "CREATE TABLE j (id int, jcol jsonb)",
        "INSERT INTO j VALUES (1, '{\"a\": 1}')",
    ] {
        ok(s, sql);
    }
}

type Answer = Result<Vec<String>, (String, String)>;

/// Parse `sql` declaring `oids`, Bind `values` as text, Execute: the
/// first cell of each row, or the error's SQLSTATE and message.
fn extended(s: &mut std::net::TcpStream, sql: &str, oids: &[u32], values: &[&str]) -> Answer {
    let mut parse = format!("\0{sql}\0").into_bytes();
    parse.extend(u16::try_from(oids.len()).unwrap().to_be_bytes());
    for o in oids {
        parse.extend(o.to_be_bytes());
    }
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0".to_vec();
    bind.extend(0u16.to_be_bytes());
    bind.extend(u16::try_from(values.len()).unwrap().to_be_bytes());
    for v in values {
        bind.extend(i32::try_from(v.len()).unwrap().to_be_bytes());
        bind.extend(v.as_bytes());
    }
    bind.extend(0u16.to_be_bytes());
    send_msg(s, b'B', &bind);
    send_execute(s, "");
    send_sync(s);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        let at = |code| field(&e.body, code).unwrap_or_default();
        return Err((at(b'C'), at(b'M')));
    }
    let rows = msgs.iter().filter(|m| m.ty == b'D');
    Ok(rows
        .map(|m| String::from_utf8(cells(&m.body)[0].clone().unwrap_or_default()).unwrap())
        .collect())
}

#[test]
fn a_constant_is_computed_over_every_protocol() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    let zero: Answer = Err(("22012".to_string(), ZERO.to_string()));
    let sql = "SELECT 1/0 FROM t WHERE false";
    refused(&mut s, sql, "22012", ZERO);
    assert_eq!(extended(&mut s, sql, &[], &[]), zero, "{sql}");
    let sql = "SELECT 1/$1 FROM t WHERE false";
    assert_eq!(extended(&mut s, sql, &[23], &["0"]), zero, "{sql}");
    assert_eq!(extended(&mut s, sql, &[], &["0"]), zero, "{sql}");
    ok(&mut s, "PREPARE p(int) AS SELECT 1/$1 FROM t WHERE false");
    refused(&mut s, "EXECUTE p(0)", "22012", ZERO);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_constant_of_a_query_run_per_outer_row_is_computed_before_any_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    for sql in [
        "SELECT * FROM t, LATERAL (SELECT 1/0 FROM u WHERE u.x = t.x) l",
        "SELECT * FROM te, LATERAL (SELECT 1/0 FROM u WHERE u.x = te.x) l",
        "SELECT * FROM t, LATERAL (SELECT z FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s) l",
        "SELECT (SELECT z FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s) FROM t",
        "SELECT (SELECT z FROM (SELECT 1/0 z FROM u WHERE u.x = te.x) s) FROM te",
        "SELECT 1 = ANY (SELECT z FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s) FROM t",
        "SELECT (SELECT count(*) FROM (WITH c AS MATERIALIZED \
         (SELECT 1/0 z FROM u WHERE u.x = t.x) SELECT * FROM c) s) FROM t",
    ] {
        refused(&mut s, sql, "22012", ZERO);
    }
    // an output nothing reads is still never computed
    for (sql, want) in [
        (
            "SELECT (SELECT count(*) FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s) FROM t",
            "0,0",
        ),
        (
            "SELECT count(*) FROM t WHERE 0 = ANY \
             (SELECT count(*)::int FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s)",
            "2",
        ),
        (
            "SELECT count(*) FROM t WHERE 0 <= ANY \
             (SELECT count(*)::int FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s)",
            "2",
        ),
        (
            "SELECT count(*) FROM t WHERE 0 = ALL \
             (SELECT count(*)::int FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s)",
            "2",
        ),
        (
            "SELECT 0 = ANY (SELECT count(*)::int FROM (SELECT 1/0 z FROM u WHERE u.x = t.x) s) \
             FROM t",
            "t,t",
        ),
        (
            "SELECT (SELECT count(*) FROM (WITH c AS (SELECT 1/0 z FROM u WHERE u.x = t.x) \
             SELECT * FROM c) s) FROM t",
            "0,0",
        ),
        (
            "SELECT t.x || ':' || l.c FROM t, LATERAL (SELECT count(*) c FROM \
             (SELECT 1/0 z FROM u WHERE u.x = t.x) s) l ORDER BY t.x",
            "1:0,2:0",
        ),
        (
            "SELECT t.x || ':' || l.c FROM t, LATERAL (WITH c AS \
             (SELECT 1/0 z FROM u WHERE u.x = t.x) SELECT count(*) c FROM c) l ORDER BY t.x",
            "1:0,2:0",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_undeclared_parameter_takes_the_type_of_its_place() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    for (sql, value, want) in [
        (
            "SELECT count(*) FROM j WHERE jcol #> $1 IS NOT NULL",
            "{a}",
            "1",
        ),
        ("SELECT count(*) FROM t WHERE x = abs($1)", "1", "1"),
        ("SELECT ARRAY[$1, 2]", "1", "{1,2}"),
    ] {
        let got = extended(&mut s, sql, &[], &[value]);
        assert_eq!(got, Ok(vec![want.to_string()]), "{sql}");
    }
    // the log replays it as it ran
    let sql = "UPDATE j SET id = id + 10 WHERE jcol #> $1 IS NOT NULL";
    assert_eq!(
        extended(&mut s, sql, &[], &["{a}"]),
        Ok(Vec::new()),
        "{sql}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, "SELECT id FROM j"), "11");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
