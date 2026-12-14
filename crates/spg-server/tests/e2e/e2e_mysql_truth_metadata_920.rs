//! A truth value in a MySQL result, a comparison, a logical operator, a
//! test or a membership, is a one-digit BIGINT whatever its operands are,
//! NOT NULL unless an operand may be NULL (IS TRUE and EXISTS never are);
//! and a hex or bit literal is a VARBINARY as long as its bytes, which MySQL
//! 9.7 flags UNSIGNED for a hex one. SPG answered a BIGINT of 20, and a
//! LONGBLOB for a literal.

use std::net::TcpStream;

use crate::e2e_mysqlwire_column_meta_920::{defs, parse_def};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, query_rows, read_columns_eof, read_packet, spawn, write_packet,
};

type Def = (String, u16, u32, u8, u16, u8);

/// The definitions COM_STMT_PREPARE and then COM_STMT_EXECUTE send for
/// `sql`, and the executed row's bytes.
fn prepared(s: &mut TcpStream, sql: &str) -> (Vec<Def>, Vec<Def>, Vec<u8>) {
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &prepare);
    let (_, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "{sql}: {}", String::from_utf8_lossy(&ok));
    let n = usize::from(u16::from_le_bytes([ok[5], ok[6]]));
    let mut read = |s: &mut TcpStream| {
        let out: Vec<Def> = (0..n).map(|_| parse_def(&read_packet(s).1)).collect();
        read_columns_eof(s);
        out
    };
    let at_prepare = read(s);
    let mut execute = vec![0x17];
    execute.extend_from_slice(&ok[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &execute);
    let (_, count) = read_packet(s);
    assert_eq!(count.len(), 1, "{sql}: {}", String::from_utf8_lossy(&count));
    let at_execute = read(s);
    let (_, row) = read_packet(s);
    read_columns_eof(s);
    (at_prepare, at_execute, row)
}

/// Each definition's name, character set, length, type, the NOT NULL,
/// UNSIGNED and BINARY flags, and decimals.
fn shown(defs: Vec<Def>) -> Vec<Def> {
    (defs.into_iter())
        .map(|(name, charset, len, ty, f, dec)| (name, charset, len, ty, f & 0xa1, dec))
        .collect()
}

#[test]
fn mysql_truth_values_are_one_digit_integers() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "truth_metadata");
    exec_ok(
        &mut s,
        "CREATE TABLE t (c varchar(9) NOT NULL, n varchar(9), i int NOT NULL)",
    );
    exec_ok(&mut s, "INSERT INTO t VALUES ('abc', NULL, 7)");
    let sql = "SELECT 1 = 2 AS a, 'a' <> 'b' AS b, X'61' = X'62' AS c, 0x61 LIKE 0x62 AS d, \
               b'1' < b'10' AS e, NULL = 1 AS f, n = 'b' AS g, NOT 1 AS h, 1 AND 0 AS i, \
               X'61' XOR NULL AS j, NULL XOR NULL AS k, n IS TRUE AS l, NULL IS UNKNOWN AS m, \
               c IN ('a', 'abc') AS o, i BETWEEN 1 AND 9 AS p, EXISTS (SELECT 1) AS q, \
               1 IN (SELECT 1) AS r, NULL IN (SELECT 1) AS s FROM t";
    // measured on MySQL 9.7.4, both protocols
    let nullable = ["f", "g", "j", "k", "s"];
    let want: Vec<Def> = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
    ]
    .into_iter()
    .chain(["o", "p", "q", "r", "s"])
    .map(|n| {
        let flags = if nullable.contains(&n) { 0x80 } else { 0x81 };
        (n.to_owned(), 63, 1, 0x08, flags, 0)
    })
    .collect();
    assert_eq!(shown(defs(&mut s, sql)), want);
    let (at_prepare, at_execute, row) = prepared(&mut s, sql);
    assert_eq!(shown(at_prepare), want);
    assert_eq!(shown(at_execute), want);
    let values = [0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 0];
    let mut expected = vec![0, 0x80, 0x19, 0x08];
    for (at, v) in values.iter().enumerate() {
        if !nullable.contains(&want[at].0.as_str()) {
            expected.extend_from_slice(&[*v, 0, 0, 0, 0, 0, 0, 0]);
        }
    }
    assert_eq!(row, expected);
    let text = |v: &str| Some(v.to_owned());
    assert_eq!(
        query_rows(&mut s, sql),
        [vec![
            text("0"),
            text("1"),
            text("0"),
            text("0"),
            text("1"),
            None,
            None,
            text("0"),
            text("0"),
            None,
            None,
            text("0"),
            text("1"),
            text("1"),
            text("1"),
            text("1"),
            text("1"),
            None,
        ]]
    );
}

#[test]
fn mysql_hex_and_bit_literals_are_varbinary_of_their_bytes() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_literal_metadata");
    let sql = "SELECT X'' AS e, X'6162' AS a, 0x616263 AS b, b'101' AS c, \
               b'111111111' AS d, 0b101 AS f, (X'61') AS g, (/* c */ b'1') AS h, \
               (/* c */ X'61') AS k";
    // measured on MySQL 9.7.4: a hex literal is UNSIGNED, a bit literal not
    let want: Vec<Def> = [
        ("e", 0, 0xa1),
        ("a", 2, 0xa1),
        ("b", 3, 0xa1),
        ("c", 1, 0x81),
        ("d", 2, 0x81),
        ("f", 1, 0x81),
        ("g", 1, 0xa1),
        ("h", 1, 0x81),
        ("k", 1, 0xa1),
    ]
    .into_iter()
    .map(|(n, len, flags)| (n.to_owned(), 63, len, 0xfd, flags, 0))
    .collect();
    assert_eq!(shown(defs(&mut s, sql)), want);
    let (at_prepare, at_execute, row) = prepared(&mut s, sql);
    assert_eq!(shown(at_prepare), want);
    assert_eq!(shown(at_execute), want);
    let bytes = [
        &[0][..],
        &[2, b'a', b'b'],
        &[3, b'a', b'b', b'c'],
        &[1, 5],
        &[2, 1, 0xff],
        &[1, 5],
        &[1, b'a'],
        &[1, 1],
        &[1, b'a'],
    ]
    .concat();
    assert_eq!(row, [&[0, 0, 0][..], &bytes].concat());
}

#[test]
fn mysql_in_over_a_union_may_be_null() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "truth_union");
    exec_ok(&mut s, "CREATE TABLE t (i int NOT NULL)");
    exec_ok(&mut s, "INSERT INTO t VALUES (7)");
    let sql = "SELECT 1 IN (SELECT 2 UNION SELECT NULL) AS a, \
               (1 IN (SELECT 2 UNION SELECT NULL)) IS NULL AS b, \
               1 IN (SELECT 2 UNION SELECT 3) AS c, 1 IN (SELECT NULL UNION SELECT 2) AS d, \
               (1 IN (SELECT 2 UNION ALL SELECT NULL)) IS NOT NULL AS e";
    let text = |v: &str| Some(v.to_owned());
    assert_eq!(
        query_rows(&mut s, sql),
        [vec![None, text("1"), text("0"), None, text("0")]]
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT i FROM t WHERE (1 IN (SELECT 2 UNION SELECT NULL)) IS NULL"
        ),
        [vec![text("7")]]
    );
    // a correlated subquery runs per row, so the IS NULL sees the IN itself
    let correlated = "1 IN (SELECT 2 FROM t t2 WHERE t2.i = t.i UNION SELECT NULL)";
    assert_eq!(
        query_rows(
            &mut s,
            &format!("SELECT {correlated} AS a, ({correlated}) IS NULL AS b FROM t")
        ),
        [vec![None, text("1")]]
    );
    assert_eq!(
        query_rows(
            &mut s,
            &format!("SELECT i FROM t WHERE ({correlated}) IS NULL")
        ),
        [vec![text("7")]]
    );
    let sql_correlated = format!("SELECT {correlated} AS a, ({correlated}) IS NULL AS b FROM t");
    let want_correlated: Vec<Def> = [("a", 0x80), ("b", 0x81)]
        .into_iter()
        .map(|(n, flags)| (n.to_owned(), 63, 1, 0x08, flags, 0))
        .collect();
    assert_eq!(shown(defs(&mut s, &sql_correlated)), want_correlated);
    // measured on MySQL 9.7.4, both protocols: a UNION is nullable even of constants
    let want: Vec<Def> = [
        ("a", 0x80),
        ("b", 0x81),
        ("c", 0x80),
        ("d", 0x80),
        ("e", 0x81),
    ]
    .into_iter()
    .map(|(n, flags)| (n.to_owned(), 63, 1, 0x08, flags, 0))
    .collect();
    assert_eq!(shown(defs(&mut s, sql)), want);
    let (at_prepare, at_execute, row) = prepared(&mut s, sql);
    assert_eq!(shown(at_prepare), want);
    assert_eq!(shown(at_execute), want);
    let mut expected = vec![0, 0x24];
    for v in [1, 0, 0] {
        expected.extend_from_slice(&[v, 0, 0, 0, 0, 0, 0, 0]);
    }
    assert_eq!(row, expected);
}

mod binary_search;
pub(crate) mod both;
mod json_quote_binary;
mod row_operand;
