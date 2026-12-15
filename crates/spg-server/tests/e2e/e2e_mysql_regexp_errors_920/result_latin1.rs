//! The string regexp_substr and regexp_replace make of a binary operand is
//! latin1 (Windows-1252) to MySQL 9.7.4, which turns it into the
//! connection's character set as it sends it, in the text and the binary
//! protocol, although it declares the column binary: `é`, the byte E9,
//! goes out as C3 A9. With `character_set_results` NULL, `binary` or
//! latin1 the byte goes out itself, and ascii has `?` for it. A function
//! reading it, a UNION and a table it is stored in give the byte itself.

use super::result_values::{Prepared, prepared};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, is_result_eof, read_columns_eof, read_lenenc,
    read_lenenc_string, read_packet, send_query, spawn, write_packet,
};

/// Each row's one value as sent.
fn sent(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<u8>> {
    send_query(s, sql);
    let (_, head) = read_packet(s);
    assert_eq!(read_lenenc(&head, 0).0, 1, "{sql}: {head:?}");
    read_packet(s);
    read_columns_eof(s);
    let mut rows = Vec::new();
    loop {
        let (_, row) = read_packet(s);
        if is_result_eof(&row) {
            return rows;
        }
        rows.push(read_lenenc_string(&row, 0).0);
    }
}

#[test]
fn a_mysql_binary_regexp_string_goes_out_in_the_connections_character_set() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_latin1");
    for sql in [
        "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci",
        "CREATE TABLE t (id int, v varchar(9), bl blob)",
        "INSERT INTO t VALUES (1, 'é', '.'), (2, '€Ÿ', '.+')",
        "CREATE VIEW vw AS SELECT id, regexp_substr(v, bl) a FROM t",
        "CREATE TABLE c AS SELECT id, regexp_substr(v, bl) a FROM t",
    ] {
        exec_ok(&mut s, sql);
    }
    let text = ["é".as_bytes(), "€Ÿ".as_bytes()];
    let raw: [&[u8]; 2] = [b"\xe9", b"\x80\x9f"];
    for (sql, want) in [
        ("SELECT regexp_substr(v, bl) FROM t ORDER BY id", text),
        ("SELECT a FROM vw ORDER BY id", text),
        (
            "SELECT d.r FROM (SELECT id, regexp_substr(v, bl) r FROM t) d ORDER BY d.id",
            text,
        ),
        (
            "SELECT concat(regexp_substr(v, bl)) FROM t ORDER BY id",
            raw,
        ),
        ("SELECT a FROM c ORDER BY id", raw),
        (
            "SELECT regexp_substr(v, bl) FROM t WHERE id = 1 UNION ALL SELECT X'809F'",
            raw,
        ),
    ] {
        assert_eq!(sent(&mut s, sql), want, "{sql}");
    }
    let scalar = "SELECT (SELECT regexp_substr(v, bl) FROM t WHERE id = 1)";
    assert_eq!(sent(&mut s, scalar), ["é".as_bytes()]);
    let Prepared::Rows(_, _, rows) =
        prepared(&mut s, "SELECT regexp_substr(v, bl) FROM t ORDER BY id")
    else {
        panic!("refused")
    };
    assert_eq!(rows, [[Some("é".into())], [Some("€Ÿ".into())]]);
}

/// The bytes of the one value `sql`, prepared, gives.
fn sent_prepared(s: &mut std::net::TcpStream, sql: &str) -> Vec<u8> {
    write_packet(s, 0, &[&[0x16], sql.as_bytes()].concat());
    let (_, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "{sql}: {ok:?}");
    read_packet(s);
    read_columns_eof(s);
    write_packet(s, 0, &[&[0x17], &ok[1..5], &[0, 1, 0, 0, 0]].concat());
    read_packet(s);
    read_packet(s);
    read_columns_eof(s);
    let (_, row) = read_packet(s);
    assert!(is_result_eof(&read_packet(s).1));
    read_lenenc_string(&row, 2).0
}

#[test]
fn character_set_results_says_what_a_mysql_binary_regexp_string_goes_out_in() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_results");
    for sql in [
        "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci",
        "CREATE TABLE t (v varchar(9), bl blob)",
        "INSERT INTO t VALUES ('é€ā', '.+')",
    ] {
        exec_ok(&mut s, sql);
    }
    let sql = "SELECT regexp_substr(v, bl) FROM t";
    let text = "é€?".as_bytes();
    let raw: &[u8] = b"\xe9\x80?";
    for (results, want) in [
        ("utf8mb4", text),
        ("latin1", raw),
        ("utf8mb3", text),
        ("NULL", raw),
        ("binary", raw),
        ("ascii", b"???"),
    ] {
        exec_ok(&mut s, &format!("SET character_set_results = {results}"));
        assert_eq!(sent(&mut s, sql), [want], "{results}");
        assert_eq!(sent_prepared(&mut s, sql), want, "{results}");
    }
}
