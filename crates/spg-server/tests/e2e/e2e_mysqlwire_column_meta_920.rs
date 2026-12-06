//! 9.2.0 — a MySQL column definition carries the character set and flags
//! MySQL 9.7 gives it: `binary` (63) for numbers, dates and times and
//! binary strings, with BLOB and BINARY for a BLOB, BINARY for a date or
//! time, and a varchar's length in bytes of utf8mb4. SPG sent every column
//! as utf8mb4 text, so a client decoded a BLOB's bytes as a string.
//!
//! A temporal column is MySQL's type too: DATETIME for a datetime column
//! and for `now()`, TIMESTAMP for one declared so, TIME for a time, each as
//! long as its fractional seconds make it and with those as its decimals,
//! grouped or not. SPG sent TIMESTAMP of length 26 for all of them and a
//! time as a string; a prepared statement's time is MySQL's binary TIME.
//!
//! An integer or truth value an expression computes is MySQL's BIGINT and,
//! like every number not read from a column, flagged BINARY; a column keeps
//! its type through a view, a derived table and a subquery; a NULL literal
//! is of type NULL and named `NULL`; and a grouped, DISTINCT or UNION
//! result flags no computed number BINARY.

use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, is_result_eof, read_columns_eof, read_lenenc,
    read_lenenc_string, read_packet, send_query,
};
use crate::e2e_table_locks_920::unique_dir;

type Def = (String, u16, u32, u8, u16, u8);

/// A column definition's name, character set, length, type, flags and decimals.
pub(crate) fn parse_def(def: &[u8]) -> Def {
    let mut pos = 0;
    for _ in 0..4 {
        pos += read_lenenc_string(def, pos).1;
    }
    let (name, used) = read_lenenc_string(def, pos);
    pos += used;
    pos += read_lenenc_string(def, pos).1 + 1;
    let charset = u16::from_le_bytes([def[pos], def[pos + 1]]);
    let length = u32::from_le_bytes(def[pos + 2..pos + 6].try_into().unwrap());
    let flags = u16::from_le_bytes([def[pos + 7], def[pos + 8]]);
    let name = String::from_utf8(name).unwrap();
    (name, charset, length, def[pos + 6], flags, def[pos + 9])
}

/// Each column's definition in `sql`'s result.
pub(crate) fn defs(s: &mut TcpStream, sql: &str) -> Vec<Def> {
    send_query(s, sql);
    let (_, cc) = read_packet(s);
    let (n, _) = read_lenenc(&cc, 0);
    let mut out = Vec::new();
    for _ in 0..n {
        out.push(parse_def(&read_packet(s).1));
    }
    read_columns_eof(s);
    while !is_result_eof(&read_packet(s).1) {}
    out
}

#[test]
fn a_column_definition_carries_mysql_s_charset_and_flags() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (n int NOT NULL, s varchar(10), dt datetime, b blob)",
    );
    exec_ok(&mut my, "INSERT INTO t VALUES (1, 'x', NULL, x'00ff')");
    // NO_DEFAULT_VALUE: NOT NULL with no default, as MySQL flags it
    let (not_null, no_default, blob, binary) = (0x01, 0x1000, 0x10, 0x80);
    assert_eq!(
        defs(&mut my, "SELECT n, s, dt, b FROM t"),
        [
            ("n".to_string(), 63, 11, 0x03, not_null | no_default, 0),
            ("s".to_string(), 45, 40, 0xfd, 0, 0),
            ("dt".to_string(), 63, 19, 0x0c, binary, 0),
            ("b".to_string(), 63, 16_777_215, 0xfc, blob | binary, 0),
        ]
    );
}

const TIMESTAMP: u8 = 0x07;
const TIME: u8 = 0x0b;
const DATETIME: u8 = 0x0c;

#[test]
fn a_temporal_column_is_of_mysql_s_type() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (a datetime, b timestamp, d time, e datetime(3), f time(2))",
    );
    exec_ok(
        &mut my,
        "INSERT INTO t VALUES ('2024-01-02 03:04:05', '2024-01-02 03:04:05', '03:04:05', \
         '2024-01-02 03:04:05.123', '01:02:03.45')",
    );
    let kinds = |sql: &str, my: &mut _| -> Vec<(u8, u32, u8)> {
        defs(my, sql)
            .into_iter()
            .map(|(_, _, len, ty, _, decimals)| (ty, len, decimals))
            .collect()
    };
    let want = [
        (DATETIME, 19, 0),
        (TIMESTAMP, 19, 0),
        (TIME, 10, 0),
        (DATETIME, 23, 3),
        (TIME, 13, 2),
        (DATETIME, 19, 0),
    ];
    assert_eq!(kinds("SELECT a, b, d, e, f, now() FROM t", &mut my), want);
    // `*` and `t.*` carry each column's declaration as naming it does
    let columns = &want[..5];
    assert_eq!(kinds("SELECT * FROM t", &mut my), columns);
    assert_eq!(kinds("SELECT t.* FROM t", &mut my), columns);
    let grouped = "SELECT a, b, d, e, f, MAX(b) FROM t GROUP BY a, b, d, e, f";
    let want = [
        (DATETIME, 19, 0),
        (TIMESTAMP, 19, 0),
        (TIME, 10, 0),
        (DATETIME, 23, 3),
        (TIME, 13, 2),
        (TIMESTAMP, 19, 0),
    ];
    assert_eq!(kinds(grouped, &mut my), want);
}

/// MySQL's binary TIME: length, sign, days, hours, minutes, seconds and
/// microseconds when there are any.
#[test]
fn a_prepared_time_is_mysql_s_binary_time() {
    use crate::e2e_mysqlwire_stmt::{
        auth_open, read_packet, send_prepare, send_query, spawn, write_packet,
    };
    let (_guard, addr) = spawn();
    let mut s = auth_open(&addr);
    for q in [
        "CREATE TABLE t (f time(2))",
        "INSERT INTO t VALUES ('01:02:03.45')",
    ] {
        send_query(&mut s, q);
        let _ = read_packet(&mut s);
    }
    send_prepare(&mut s, "SELECT f FROM t");
    let (_, ok) = read_packet(&mut s);
    let stmt_id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    for _ in 0..=u16::from_le_bytes(ok[5..7].try_into().unwrap()) {
        let _ = read_packet(&mut s);
    }
    let mut exec = vec![0x17];
    exec.extend_from_slice(&stmt_id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut s, 0, &exec);
    for _ in 0..3 {
        let _ = read_packet(&mut s); // count, definition, EOF
    }
    let (_, row) = read_packet(&mut s);
    let at = 1 + (1 + 7 + 2) / 8;
    let mut want = vec![12, 0, 0, 0, 0, 0, 1, 2, 3];
    want.extend_from_slice(&450_000u32.to_le_bytes());
    assert_eq!(&row[at..at + 13], want.as_slice());
}

const LONG: u8 = 0x03;
const LONGLONG: u8 = 0x08;

/// Each column as `name:type`, its type byte in hex, `b` after a number
/// flagged BINARY.
fn kinds(my: &mut TcpStream, sql: &str) -> String {
    let shown = defs(my, sql).into_iter().map(|(name, _, _, ty, flags, _)| {
        format!(
            "{name}:{ty:02x}{}",
            if flags & 0x80 != 0 { "b" } else { "" }
        )
    });
    shown.collect::<Vec<_>>().join(" ")
}

#[test]
fn a_result_column_is_typed_and_flagged_as_mysql_reads_it() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for q in [
        "CREATE TABLE t (i int, s smallint)",
        "INSERT INTO t VALUES (1, 2)",
        "CREATE VIEW v AS SELECT i, s, i + 0 AS e, coalesce(i, 0) AS k FROM t",
        "CREATE TABLE c AS SELECT coalesce(i, 0) AS a FROM t",
    ] {
        exec_ok(&mut my, q);
    }
    // each case as MySQL 9.7 answers it
    for (sql, want) in [
        (
            "SELECT i, 1, coalesce(i, 0), i > 0, nUlL FROM t",
            "i:03 1:08b coalesce(i, 0):08b i > 0:08b NULL:06b",
        ),
        (
            "SELECT max(s), count(*), max(s) + 1 AS m FROM t",
            "max(s):02b count(*):08b m:08b",
        ),
        // a subquery is of its item's type, a derived table's column of its own
        (
            "SELECT (SELECT i FROM t) AS q, (SELECT 1) AS k, x FROM (SELECT i + 0 AS x FROM t) d",
            "q:03b k:08b x:08b",
        ),
        // a view's column keeps its kind, named or through `*`
        ("SELECT i, s, e, k FROM v", "i:03 s:02 e:08b k:08b"),
        ("SELECT * FROM v", "i:03 s:02 e:08b k:08b"),
        ("SELECT v.* FROM v", "i:03 s:02 e:08b k:08b"),
        // a table made from a result reads its columns as columns
        ("SELECT a FROM c", "a:03"),
        // grouped, DISTINCT and UNION results flag no computed number BINARY
        (
            "SELECT i + 1 AS g, count(*) AS n FROM t GROUP BY i + 1",
            "g:08 n:08",
        ),
        ("SELECT DISTINCT i + 1 AS g, i + 2 AS n FROM t", "g:08 n:08"),
        (
            "SELECT i + 1 AS g, i + 2 AS n FROM t UNION SELECT 2, 3",
            "g:08 n:08",
        ),
        // a grouped query's keys and aggregates are read back from the
        // grouping, what it computes over them is not, nor is a constant
        (
            "SELECT coalesce(i, 0) AS g, max(s) AS n, max(s) + 1 AS m FROM t GROUP BY coalesce(i, 0)",
            "g:08 n:02 m:08b",
        ),
        ("SELECT k FROM v GROUP BY k", "k:08"),
        ("SELECT k, count(*) AS n FROM v GROUP BY k", "k:08 n:08"),
        ("SELECT k, count(*) AS n FROM v GROUP BY 1", "k:08 n:08"),
        (
            "SELECT coalesce(i, 0) AS g, count(*) AS n FROM t GROUP BY g",
            "g:08 n:08",
        ),
        ("SELECT DISTINCT * FROM v", "i:03 s:02 e:08 k:08"),
        ("SELECT (SELECT max(i) FROM t) AS q", "q:03b"),
        ("SELECT DISTINCT i + 1 AS g, 1 AS k FROM t", "g:08 k:08b"),
    ] {
        assert_eq!(kinds(&mut my, sql), want, "{sql}");
    }
    // a NULL literal is binary, of length 0
    let null = defs(&mut my, "SELECT NULL").remove(0);
    assert_eq!((null.1, null.2), (63, 0));
}

/// A computed integer or truth value is sent as the BIGINT its column says,
/// eight bytes in a prepared statement's binary row.
#[test]
fn a_prepared_computed_integer_is_eight_bytes() {
    use crate::e2e_mysqlwire_stmt::{auth_open, send_prepare, spawn, write_packet};
    let (_guard, addr) = spawn();
    let mut s = auth_open(&addr);
    for q in ["CREATE TABLE t (i int)", "INSERT INTO t VALUES (7)"] {
        send_query(&mut s, q);
        let _ = read_packet(&mut s);
    }
    send_prepare(&mut s, "SELECT coalesce(i, 0), i > 0, i FROM t");
    let (_, ok) = read_packet(&mut s);
    let stmt_id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let types = |s: &mut _| -> Vec<u8> { (0..3).map(|_| parse_def(&read_packet(s).1).3).collect() };
    // the prepared statement's columns, and the executed result's, are those types
    assert_eq!(types(&mut s), [LONGLONG, LONGLONG, LONG]);
    let _ = read_packet(&mut s); // EOF
    let mut exec = vec![0x17];
    exec.extend_from_slice(&stmt_id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut s, 0, &exec);
    let _ = read_packet(&mut s); // column count
    assert_eq!(types(&mut s), [LONGLONG, LONGLONG, LONG]);
    let _ = read_packet(&mut s); // EOF
    let (_, row) = read_packet(&mut s);
    let at = 1 + (3 + 7 + 2) / 8;
    let mut want = 7i64.to_le_bytes().to_vec();
    want.extend_from_slice(&1i64.to_le_bytes());
    want.extend_from_slice(&7i32.to_le_bytes());
    assert_eq!(&row[at..], want.as_slice());
}
