//! 9.2.0 — a MySQL column definition names where the column is read from,
//! as MySQL 9.7 does: its schema, its table as the statement names it, the
//! source table, and the source column's key flags (PRI_KEY, UNIQUE_KEY,
//! MULTIPLE_KEY, PART_KEY, AUTO_INCREMENT, UNSIGNED, NO_DEFAULT_VALUE),
//! through an alias, `*`, a join, a view and a derived table; an
//! expression names none. SPG sent them all empty, so JDBC's
//! `getTableName` and `isAutoIncrement` answered nothing.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, is_result_eof, read_columns_eof, read_lenenc,
    read_lenenc_string, read_packet, send_query, spawn,
};
use crate::e2e_mysqlwire_stmt::{send_prepare, write_packet};

/// A column definition's schema, table, source table and key flags.
fn origin(def: &[u8]) -> String {
    let mut pos = read_lenenc_string(def, 0).1;
    let mut text = Vec::new();
    for _ in 0..5 {
        let (v, used) = read_lenenc_string(def, pos);
        text.push(String::from_utf8(v).unwrap());
        pos += used;
    }
    pos += 1; // the fixed-length marker
    let flags = u16::from_le_bytes([def[pos + 7], def[pos + 8]]);
    // the key flags alone (BINARY and NUM are the type's)
    let keys = flags & !0x0080 & !0x8000;
    format!("{}.{}.{}:{keys:#06x}", text[0], text[1], text[2])
}

/// Each column's origin in `sql`'s result.
fn origins(s: &mut TcpStream, sql: &str) -> Vec<String> {
    send_query(s, sql);
    let (_, cc) = read_packet(s);
    let (n, _) = read_lenenc(&cc, 0);
    let out = (0..n).map(|_| origin(&read_packet(s).1)).collect();
    read_columns_eof(s);
    while !is_result_eof(&read_packet(s).1) {}
    out
}

#[test]
fn a_column_names_where_it_is_read_from() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "og");
    for q in [
        "create table t (id int primary key auto_increment, a varchar(5) not null unique, \
         b int unsigned, k int, key(k))",
        "create table u (id int primary key, t_id int)",
        "create view v as select id, a as aa, b + 1 as b1 from t",
        "create view w as select aa from v",
        "insert into t (a, b) values ('x', 1)",
        "insert into u values (1, 1)",
    ] {
        exec_ok(&mut s, q);
    }
    let (id, a, b, k) = (
        "og.t.t:0x4203",
        "og.t.t:0x5005",
        "og.t.t:0x0020",
        "og.t.t:0x4008",
    );
    // each as MySQL 9.7.4 answers it
    for (sql, want) in [
        (
            "select id, a, b, k, k + 1 from t",
            vec![id, a, b, k, "..:0x0000"],
        ),
        ("select * from t", vec![id, a, b, k]),
        ("select t.* from t", vec![id, a, b, k]),
        ("select tt.id from t as tt", vec!["og.tt.t:0x4203"]),
        (
            "select t.id, u.id from t join u on u.t_id = t.id",
            vec![id, "og.u.u:0x5003"],
        ),
        (
            "select id, aa from v",
            vec!["og.v.v:0x4203", "og.v.v:0x5005"],
        ),
        (
            "select d.z from (select a z from t) d",
            vec!["og.d.t:0x5005"],
        ),
        // a view over a view reaches the table
        ("select * from w", vec!["og.w.w:0x5005"]),
        ("select count(*) from t", vec!["..:0x0001"]),
    ] {
        assert_eq!(origins(&mut s, sql), want, "{sql}");
    }
    // a prepared statement's columns, prepared and executed
    send_prepare(&mut s, "select id, a from t where id = ?");
    let (_, ok) = read_packet(&mut s);
    let stmt_id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let (cols, params) = (ok[5], ok[7]);
    for _ in 0..params {
        let _ = read_packet(&mut s);
    }
    let _ = read_packet(&mut s); // EOF after the parameters
    let prepared: Vec<String> = (0..cols).map(|_| origin(&read_packet(&mut s).1)).collect();
    assert_eq!(prepared, [id, a]);
    let _ = read_packet(&mut s); // EOF after the columns
    let mut exec = vec![0x17];
    exec.extend_from_slice(&stmt_id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    exec.extend_from_slice(&[0, 1, 0x03, 0]); // no NULLs, new types, LONG
    exec.extend_from_slice(&1i32.to_le_bytes());
    write_packet(&mut s, 0, &exec);
    let _ = read_packet(&mut s); // column count
    let executed: Vec<String> = (0..cols).map(|_| origin(&read_packet(&mut s).1)).collect();
    assert_eq!(executed, [id, a]);
}
