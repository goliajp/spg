//! A value substituted in for a parameter, a routine's argument or an outer
//! row's column is of the type it is declared as, not an untyped constant
//! written in the query, and the statement it is substituted into is not
//! analysed again for each outer row. Expected values are PostgreSQL 18.6's.

use super::refused;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_pg_extended::{read_until_ready, send_execute, send_msg, send_sync};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn tables(s: &mut std::net::TcpStream) {
    for sql in [
        "CREATE TABLE u (tags text[])",
        "INSERT INTO u VALUES ('{a}')",
        "CREATE TABLE tv (id int, v text)",
        "INSERT INTO tv VALUES (1, 'abc'), (2, '2024-01-01')",
        "CREATE TABLE ud (id int, d date)",
        "INSERT INTO ud VALUES (1, '2024-01-01')",
        "CREATE TABLE w (id int, v text, n int)",
        "INSERT INTO w VALUES (1, 'abc', 9), (2, '2024-01-01', 9)",
    ] {
        ok(s, sql);
    }
}

#[test]
fn a_text_value_stays_text_in_a_nested_query() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    for sql in [
        "PREPARE a1(text) AS SELECT count(q) FROM (SELECT tags || $1 q FROM u) s",
        "PREPARE a3(varchar) AS SELECT count(q) FROM (SELECT tags || $1 q FROM u) s",
        "PREPARE a7(text) AS WITH c AS (SELECT tags || $1 q FROM u) SELECT count(*) FROM c",
        "PREPARE a8(text) AS SELECT count(*) FROM tv WHERE EXISTS (SELECT tags || $1 q FROM u)",
        "PREPARE a9(text) AS UPDATE tv SET id = id \
         WHERE EXISTS (SELECT q FROM (SELECT tags || $1 q FROM u) s)",
        "PREPARE a13(text) AS SELECT count(*) FROM (SELECT id, tags || $1 q FROM u, tv) s",
        "CREATE FUNCTION f_a(x text) RETURNS bigint LANGUAGE plpgsql AS \
         $$ BEGIN RETURN (SELECT count(q) FROM (SELECT tags || x q FROM u) s); END $$",
        "CREATE FUNCTION f_b(x text) RETURNS bigint LANGUAGE sql AS \
         $$ SELECT count(q) FROM (SELECT tags || x q FROM u) s $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("EXECUTE a1('b')", "1"),
        ("EXECUTE a3('b')", "1"),
        ("EXECUTE a7('b')", "1"),
        ("EXECUTE a8('b')", "2"),
        ("EXECUTE a13('b')", "2"),
        ("SELECT f_a('b')", "1"),
        ("SELECT f_b('b')", "1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "EXECUTE a9('b')");
    // the extended protocol, the parameter's type given at Parse
    let sql = "SELECT count(q) FROM (SELECT tags || $1 q FROM u) s";
    let mut parse = format!("\0{sql}\0").into_bytes();
    parse.extend(1u16.to_be_bytes());
    parse.extend(25u32.to_be_bytes());
    send_msg(&mut s, b'P', &parse);
    let mut bind = b"\0\0".to_vec();
    bind.extend(0u16.to_be_bytes());
    bind.extend(1u16.to_be_bytes());
    bind.extend(1i32.to_be_bytes());
    bind.push(b'b');
    bind.extend(0u16.to_be_bytes());
    send_msg(&mut s, b'B', &bind);
    send_execute(&mut s, "");
    send_sync(&mut s);
    let msgs = read_until_ready(&mut s);
    let body = |ty: u8| msgs.iter().find(|m| m.ty == ty).map(|m| m.body.clone());
    let refusal = body(b'E').map(|b| String::from_utf8_lossy(&b).into_owned());
    assert_eq!(
        body(b'D').as_deref(),
        Some(&b"\0\x01\0\0\0\x011"[..]),
        "{refusal:?}"
    );
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_outer_rows_value_is_not_read_as_a_constant() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    // `'abc'::date` is never computed: its row fails the test before it
    let gated = "w.v ~ '^\\d' AND ud.d = w.v::date";
    let at = |t: &str| gated.replace("w.", &format!("{t}."));
    for (sql, want) in [
        (
            format!(
                "SELECT tv.v || ':' || l.c FROM tv, LATERAL (SELECT count(q) c FROM \
                 (SELECT 1 q FROM ud WHERE {}) s) l ORDER BY tv.id",
                at("tv")
            ),
            "abc:0,2024-01-01:1",
        ),
        (
            format!(
                "SELECT (SELECT count(*) FROM (SELECT 1 q FROM ud WHERE {}) s) \
                 FROM tv ORDER BY id",
                at("tv")
            ),
            "0,1",
        ),
        (
            format!(
                "SELECT tv.id FROM tv WHERE 1 = ANY \
                 (SELECT count(*)::int FROM (SELECT 1 FROM ud WHERE {}) s)",
                at("tv")
            ),
            "2",
        ),
        (
            format!(
                "SELECT (SELECT count(*) FROM (SELECT 1 q FROM ud WHERE {0} \
                 UNION ALL SELECT 1 FROM ud WHERE {0}) s) FROM tv ORDER BY id",
                at("tv")
            ),
            "0,2",
        ),
    ] {
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
    ok(
        &mut s,
        &format!("UPDATE w SET n = (SELECT count(*) FROM (SELECT 1 FROM ud WHERE {gated}) s)"),
    );
    assert_eq!(one(&mut s, "SELECT n FROM w ORDER BY id"), "0,1");
    // an outer row's text is text in a query nested in the subquery
    let nested = "(SELECT tags || tv.v q FROM u) s";
    for (sql, want) in [
        (
            format!("SELECT (SELECT count(q) FROM {nested}) FROM tv ORDER BY id"),
            "1,1",
        ),
        (
            format!("SELECT id FROM tv WHERE EXISTS (SELECT 1 FROM {nested}) ORDER BY id"),
            "1,2",
        ),
        (
            format!(
                "SELECT id FROM tv WHERE 1 IN (SELECT count(q)::int FROM {nested}) ORDER BY id"
            ),
            "1,2",
        ),
        (
            format!(
                "SELECT id FROM tv WHERE 1 = ANY (SELECT count(q)::int FROM {nested}) ORDER BY id"
            ),
            "1,2",
        ),
    ] {
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
    // what the types refuse is refused once, for the statement, as written
    for sql in [
        "SELECT (SELECT count(*) FROM (SELECT ud.d = tv.v q FROM ud) s) FROM tv",
        "SELECT (SELECT count(*) FROM (SELECT q FROM (SELECT ud.d = tv.v q FROM ud) s1 \
         UNION ALL SELECT 1) s) FROM tv",
    ] {
        refused(&mut s, sql, "42883", "operator does not exist: date = text");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM ud GROUP BY tv.v || 'x') FROM tv ORDER BY id"
        ),
        "1,1"
    );
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
