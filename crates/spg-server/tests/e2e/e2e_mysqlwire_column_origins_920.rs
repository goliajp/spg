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
pub(crate) fn origins(s: &mut TcpStream, sql: &str) -> Vec<String> {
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

/// Whether each column of `sql`'s result is marked NOT_NULL.
fn not_null(s: &mut TcpStream, sql: &str) -> String {
    let marks = origins(s, sql).into_iter().map(|o| {
        let flags = u16::from_str_radix(o.rsplit("0x").next().unwrap(), 16).unwrap();
        if flags & 0x0001 != 0 { 'N' } else { '-' }
    });
    marks.collect()
}

/// A computed column is NOT_NULL when MySQL 9.7 finds it cannot be NULL:
/// arithmetic and comparisons over NOT NULL columns, COALESCE with a NOT NULL
/// argument, a CASE whose every branch is, COUNT, NOW(); not a division,
/// a string or date function, an aggregate that may see no rows, a column
/// a LEFT JOIN pads, or date arithmetic. SPG marked none (and USER() one).
#[test]
fn a_computed_column_is_not_null_as_mysql_marks_it() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "nn");
    for q in [
        "create table t (id int not null, n int, s varchar(10) not null, d date not null)",
        "insert into t values (1, null, 'a', '2020-01-01')",
        "create view v2 (a, b) as select id * 2, n from t",
    ] {
        exec_ok(&mut s, q);
    }
    for (sql, want) in [
        (
            "select id + 1, n + 1, id / 2, -id, id = 1, id > n, n is null from t",
            "N--NN-N",
        ),
        (
            "select coalesce(n, 0), coalesce(n, n), ifnull(id, n), if(id > 0, id, n), if(n > 0, 1, id) from t",
            "N-N-N",
        ),
        (
            "select abs(id), length(s), upper(s), concat(s, 'x'), cast(id as signed), ord(s), truncate(id, 0) from t",
            "NN--NNN",
        ),
        (
            "select case when id > 0 then 1 else 2 end, case id when 1 then 'a' end from t",
            "N-",
        ),
        (
            "select now(), user(), d + interval 1 day, regexp_like(s, 'a') from t",
            "N--N",
        ),
        ("select count(*), count(n), sum(id), max(n) from t", "NN--"),
        (
            "select t.id + 1, u.id + 1, coalesce(u.id, 0) from t left join t u on u.n = t.id",
            "N-N",
        ),
        ("select a + 1, b + 1 from v2", "N-"),
        ("select y.k + 1 from (select id + 1 as k from t) y", "N"),
        ("select *, id + 1, n + 1 from t", "N-NNN-"),
        ("select t.*, id * 2 from t", "N-NNN"),
    ] {
        assert_eq!(not_null(&mut s, sql), want, "{sql}");
    }
}

/// Each column's wire type and whether it is marked UNSIGNED, as `8U`.
fn types(s: &mut TcpStream, sql: &str) -> String {
    send_query(s, sql);
    let (_, cc) = read_packet(s);
    let (n, _) = read_lenenc(&cc, 0);
    let out: Vec<String> = (0..n)
        .map(|_| {
            let def = read_packet(s).1;
            let mut pos = 0;
            for _ in 0..6 {
                pos += read_lenenc_string(&def, pos).1;
            }
            pos += 1;
            let flags = u16::from_le_bytes([def[pos + 7], def[pos + 8]]);
            let unsigned = if flags & 0x0020 != 0 { "U" } else { "" };
            format!("{}{unsigned}", def[pos + 6])
        })
        .collect();
    read_columns_eof(s);
    while !is_result_eof(&read_packet(s).1) {}
    out.join(",")
}

/// MySQL's CAST(x AS SIGNED / UNSIGNED) is a BIGINT (8), as `~x` is, the
/// unsigned ones marked UNSIGNED, and arithmetic, ABS and MAX over an
/// UNSIGNED column stay UNSIGNED; negation and SUM do not. SPG described
/// the casts as text (253) and `~x` as a DECIMAL (246), and marked none.
#[test]
fn a_cast_to_signed_is_a_bigint_and_unsigned_carries() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "us");
    for q in [
        "create table t (b int unsigned not null, c int not null, x decimal(5,2) not null)",
        "insert into t values (5, 3, 1.5)",
    ] {
        exec_ok(&mut s, q);
    }
    for (sql, want) in [
        (
            "select cast(c as signed), cast(x as unsigned), cast(-1 as unsigned), ~c from t",
            "8,8U,8U,8U",
        ),
        (
            "select b + 1, b - 1, -b, b * 2, b + c, c + 1, abs(b), b div 2 from t",
            "8U,8U,8,8U,8U,8,8U,8U",
        ),
        ("select sum(b), max(b + 0) from t", "246,8U"),
    ] {
        assert_eq!(types(&mut s, sql), want, "{sql}");
    }
}

/// An integer column's length is MySQL's for its type, UNSIGNED one digit
/// shorter, and YEAR is UNSIGNED ZEROFILL and not BINARY, read directly or
/// through MAX, a subquery and a view. SPG gave each its widened storage type's.
#[test]
fn an_integer_column_is_as_long_as_its_type() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "iw");
    exec_ok(
        &mut s,
        "create table t (a tinyint, au tinyint unsigned, cu mediumint unsigned, du int unsigned, y year)",
    );
    let shown: Vec<(u32, u16)> = crate::e2e_mysqlwire_column_meta_920::defs(
        &mut s,
        "select a, au, cu, du, y, max(du), (select a from t) from t group by a, au, cu, du, y",
    )
    .into_iter()
    .map(|(_, _, len, _, flags, _)| (len, flags & 0xe0))
    .collect();
    exec_ok(&mut s, "create view v as select du from t");
    let view = crate::e2e_mysqlwire_column_meta_920::defs(&mut s, "select du from v");
    assert_eq!((view[0].2, view[0].3), (10, 0x03));
    assert_eq!(
        shown,
        [
            (4, 0),
            (3, 0x20),
            (8, 0x20),
            (10, 0x20),
            (4, 0x60),
            (10, 0x20),
            (4, 0x80)
        ]
    );
}
