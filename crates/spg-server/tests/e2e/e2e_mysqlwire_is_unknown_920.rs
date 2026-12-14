//! MySQL's `x IS [NOT] UNKNOWN` takes an operand of any type, only asks
//! whether it is NULL and warns of nothing, over the text protocol and
//! prepared statements alike, a bound parameter included. SPG refused every
//! non-boolean operand, and a binary string or TEXT column was read as a
//! number first, warning 1292 on `'abc'`.

use std::net::TcpStream;

use crate::e2e_mysqlwire_column_meta_920::{defs, parse_def};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, query_rows, read_columns_eof, read_packet, spawn, write_packet,
};

/// A bound parameter: its MySQL type code and value bytes, or None for NULL.
type Param<'a> = (u8, Option<&'a [u8]>);

/// The binary row COM_STMT_EXECUTE answers for `sql` with `params` bound.
fn executed(s: &mut TcpStream, sql: &str, params: &[Param<'_>]) -> Vec<u8> {
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &prepare);
    let (_, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "{sql}: {}", String::from_utf8_lossy(&ok));
    let columns = u16::from_le_bytes([ok[5], ok[6]]);
    let bound = u16::from_le_bytes([ok[7], ok[8]]);
    assert_eq!(usize::from(bound), params.len(), "{sql}");
    for _ in 0..bound {
        read_packet(s);
    }
    if bound > 0 {
        read_columns_eof(s);
    }
    for _ in 0..columns {
        read_packet(s);
    }
    read_columns_eof(s);
    let mut execute = vec![0x17];
    execute.extend_from_slice(&ok[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    if !params.is_empty() {
        let mut nulls = vec![0u8; params.len().div_ceil(8)];
        let mut types = Vec::new();
        let mut values = Vec::new();
        for (at, (ty, value)) in params.iter().enumerate() {
            types.extend_from_slice(&[*ty, 0]);
            match value {
                None => nulls[at / 8] |= 1 << (at % 8),
                Some(v) if *ty == 0x08 => values.extend_from_slice(v),
                Some(v) => {
                    values.push(u8::try_from(v.len()).unwrap());
                    values.extend_from_slice(v);
                }
            }
        }
        execute.extend_from_slice(&nulls);
        execute.push(1);
        execute.extend_from_slice(&types);
        execute.extend_from_slice(&values);
    }
    write_packet(s, 0, &execute);
    let (_, count) = read_packet(s);
    assert_eq!(
        count,
        [columns as u8],
        "{sql}: {}",
        String::from_utf8_lossy(&count)
    );
    for _ in 0..columns {
        parse_def(&read_packet(s).1);
    }
    read_columns_eof(s);
    let (_, row) = read_packet(s);
    read_columns_eof(s);
    let mut close = vec![0x19];
    close.extend_from_slice(&ok[1..5]);
    write_packet(s, 0, &close);
    row
}

/// The binary row of two NOT NULL BIGINT truth values.
fn two_truths(a: bool, b: bool) -> Vec<u8> {
    let mut row = vec![0, 0];
    for v in [a, b] {
        row.extend_from_slice(&[u8::from(v), 0, 0, 0, 0, 0, 0, 0]);
    }
    row
}

fn no_warnings(s: &mut TcpStream, sql: &str) {
    assert_eq!(
        query_rows(s, "SHOW WARNINGS"),
        Vec::<Vec<Option<String>>>::new(),
        "{sql}"
    );
}

#[test]
fn mysql_is_unknown_takes_any_operand_over_the_wire() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "is_unknown");
    exec_ok(
        &mut s,
        "CREATE TABLE t (vb varbinary(9), tx text, bl blob, e enum('a','b'), n int)",
    );
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES ('abc', 'abc', 'abc', 'b', NULL)",
    );
    // measured on MySQL 9.7.4, both protocols: a one-digit BIGINT NOT NULL, no warnings
    let operands = [
        ("1", false),
        ("0", false),
        ("2.5", false),
        ("0e0", false),
        ("'abc'", false),
        ("'1x'", false),
        ("x'61'", false),
        ("0x0102030405060708090a0b", false),
        ("NULL", true),
        ("vb", false),
        ("tx", false),
        ("bl", false),
        ("e", false),
        ("n", true),
    ];
    let text = |v: bool| Some(if v { "1" } else { "0" }.to_owned());
    for (operand, unknown) in operands {
        let sql = format!("SELECT {operand} IS UNKNOWN AS a, {operand} IS NOT UNKNOWN AS b FROM t");
        let want: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|n| (n.to_owned(), 63, 1, 0x08, 0x81, 0))
            .collect();
        let shown: Vec<_> = (defs(&mut s, &sql).into_iter())
            .map(|(n, c, l, t, f, d)| (n, c, l, t, f & 0xa1, d))
            .collect();
        assert_eq!(shown, want, "{sql}");
        no_warnings(&mut s, &sql);
        assert_eq!(
            query_rows(&mut s, &sql),
            [vec![text(unknown), text(!unknown)]],
            "{sql}"
        );
        no_warnings(&mut s, &sql);
        assert_eq!(
            executed(&mut s, &sql, &[]),
            two_truths(unknown, !unknown),
            "{sql}"
        );
        no_warnings(&mut s, &sql);
    }
}

#[test]
fn mysql_is_unknown_of_a_bound_parameter() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "is_unknown_bound");
    let sql = "SELECT ? IS UNKNOWN AS a, ? IS NOT UNKNOWN AS b";
    let one = 1i64.to_le_bytes();
    let wide = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    // measured on MySQL 9.7.4: a BIGINT, a VAR_STRING, a BLOB and a NULL
    for (param, unknown) in [
        ((0x08, Some(&one[..])), false),
        ((0xfd, Some(&b"abc"[..])), false),
        ((0xfc, Some(&wide[..])), false),
        ((0x06, None), true),
    ] {
        assert_eq!(
            executed(&mut s, sql, &[param, param]),
            two_truths(unknown, !unknown),
            "{param:?}"
        );
        no_warnings(&mut s, sql);
    }
}
