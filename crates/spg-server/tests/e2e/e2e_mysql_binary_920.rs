//! 9.2.0 — MySQL's `VARBINARY(n)` and `BINARY(n)` keep their length. SPG
//! parsed the length and dropped it, storing the column as a BLOB: an
//! over-long value went in whole, `BINARY(4)` kept `'ab'` two bytes long so
//! it compared equal to `'ab'`, and both read back as `blob`. MySQL 9.7.0's
//! answers are the expected ones.
//!
//! A `CHAR(n)` reads without its padding, as MySQL reads it: SPG answered
//! `concat(c, 'z')` with `y  z` where MySQL answers `yz`, and so through a
//! subquery, a grouping and `max`.
//!
//! The column definitions are MySQL's: a CHAR is MySQL's STRING, a
//! BINARY(n) or VARBINARY(n) a STRING or VAR_STRING of n bytes flagged
//! BINARY but not BLOB, and a scalar subquery of a DATETIME(3) keeps its
//! digits and may be NULL.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<Option<String>>> {
    query_rows(s, sql)
}

fn some(xs: &[&str]) -> Vec<Option<String>> {
    xs.iter().map(|x| Some(String::from(*x))).collect()
}

const TOO_LONG: (u16, &str) = (1406, "22001");
const INCORRECT: &str = "Incorrect prefix key; the used key part isn't a string, the used \
                         length is longer than the key part, or the storage engine doesn't \
                         support unique prefix keys";

#[test]
fn a_binary_column_keeps_its_length() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table vb (id int primary key, a varbinary(4), b binary(4), c blob)",
    );
    exec_ok(&mut s, "insert into vb values (1, 'ab', 'ab', 'ab')");
    assert_eq!(
        rows(
            &mut s,
            "select hex(a), hex(b), length(a), length(b) from vb"
        ),
        [some(&["6162", "61620000", "2", "4"])]
    );
    // the padding is part of the value
    assert_eq!(
        rows(&mut s, "select b = 'ab', b = 'ab\\0\\0', a = 'ab' from vb"),
        [some(&["0", "1", "1"])]
    );
    for (sql, col) in [
        ("insert into vb values (2, 'abcdef', 'x', 'x')", "a"),
        ("insert into vb values (3, 'x', 'abcdef', 'x')", "b"),
        ("update vb set b = x'0102030405' where id = 1", "b"),
    ] {
        let (code, state, msg) = err_of(&mut s, sql);
        assert_eq!((code, state.as_str()), TOO_LONG, "{sql}");
        assert_eq!(
            msg,
            format!("Data too long for column '{col}' at row 1"),
            "{sql}"
        );
    }
    exec_ok(&mut s, "update vb set b = x'01' where id = 1");
    assert_eq!(rows(&mut s, "select hex(b) from vb"), [some(&["01000000"])]);
    // a bare BINARY is one byte
    exec_ok(&mut s, "create table vb2 (b binary)");
    let (code, _, _) = err_of(&mut s, "insert into vb2 values ('ab')");
    assert_eq!(code, 1406);
}

#[test]
fn a_binary_column_reads_back_as_declared() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table vb (id int primary key, a varbinary(4), b binary(4), c blob)",
    );
    let create = rows(&mut s, "show create table vb");
    let text = create[0][1].clone().unwrap();
    assert!(
        text.contains(
            "  `a` varbinary(4) DEFAULT NULL,\n  `b` binary(4) DEFAULT NULL,\n  `c` blob,"
        ),
        "{text}"
    );
    assert_eq!(
        rows(
            &mut s,
            "select column_name, data_type, column_type, character_maximum_length, \
             character_octet_length from information_schema.columns \
             where table_name = 'vb' and column_name <> 'id' order by ordinal_position"
        ),
        [
            some(&["a", "varbinary", "varbinary(4)", "4", "4"]),
            some(&["b", "binary", "binary(4)", "4", "4"]),
            some(&["c", "blob", "blob", "65535", "65535"]),
        ]
    );
}

#[test]
fn a_blob_needs_a_prefix_and_a_prefix_fits_its_column() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    // a (VAR)BINARY keys whole; a BLOB does not
    exec_ok(&mut s, "create table k1 (b binary(16) primary key)");
    exec_ok(&mut s, "create table k3 (c blob, key (c(10)))");
    exec_ok(&mut s, "create table k5 (a varbinary(8), key (a(3)))");
    for sql in [
        "create table k2 (c blob primary key)",
        "create index ik on k3 (c)",
        "alter table k3 add key (c)",
    ] {
        let (code, state, msg) = err_of(&mut s, sql);
        assert_eq!((code, state.as_str()), (1170, "42000"), "{sql}");
        assert_eq!(
            msg,
            "BLOB/TEXT column 'c' used in key specification without a key length"
        );
    }
    for sql in [
        "create table k4 (a varbinary(4), key (a(10)))",
        "create table p1 (a varchar(4), key (a(10)))",
        "create table p2 (a char(4), unique key (a(5)))",
        "create table p3 (a int, key (a(2)))",
        "create index i5 on k5 (a(9))",
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (1089, "HY000".into(), INCORRECT.into()),
            "{sql}"
        );
    }
}

/// An UPDATE is held to what an INSERT is: strict MySQL refuses in its own
/// words, with the row; a non-strict session bends the value and warns.
#[test]
fn an_update_is_refused_or_bent_as_an_insert_is() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table u (id int primary key, s varchar(3), t tinyint, d decimal(3,1))",
    );
    exec_ok(&mut s, "insert into u values (1, 'ab', 1, 1.0)");
    for (sql, code, state, msg) in [
        (
            "update u set s = 'abcdef' where id = 1",
            1406,
            "22001",
            "Data too long for column 's' at row 1",
        ),
        (
            "update u set t = 300 where id = 1",
            1264,
            "22003",
            "Out of range value for column 't' at row 1",
        ),
        (
            "update u set d = 999 where id = 1",
            1264,
            "22003",
            "Out of range value for column 'd' at row 1",
        ),
        (
            "update u set t = 'abc' where id = 1",
            1366,
            "HY000",
            "Incorrect integer value: 'abc' for column 't' at row 1",
        ),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (code, state.into(), msg.into()),
            "{sql}"
        );
    }
    exec_ok(&mut s, "set session sql_mode = ''");
    exec_ok(
        &mut s,
        "create table w (id int primary key, s varchar(3), t tinyint, b binary(2))",
    );
    exec_ok(&mut s, "insert into w values (1, 'ab', 1, 'a')");
    exec_ok(
        &mut s,
        "update w set s = 'abcdef', t = 300, b = 'xyz' where id = 1",
    );
    assert_eq!(
        rows(&mut s, "show warnings"),
        [
            some(&["Warning", "1265", "Data truncated for column 's' at row 1"]),
            some(&[
                "Warning",
                "1264",
                "Out of range value for column 't' at row 1"
            ]),
            some(&["Warning", "1265", "Data truncated for column 'b' at row 1"]),
        ]
    );
    assert_eq!(
        rows(&mut s, "select s, t, hex(b) from w"),
        [some(&["abc", "127", "7879"])]
    );
}

#[test]
fn a_char_reads_without_its_padding() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table ch (c char(3), n int)");
    exec_ok(&mut s, "insert into ch values ('y', 1), ('ab', 2)");
    // each as MySQL 9.7 answers it
    for (sql, want) in [
        (
            "select concat(c, 'z'), hex(c), reverse(c) from ch order by n",
            vec![some(&["yz", "79", "y"]), some(&["abz", "6162", "ba"])],
        ),
        (
            "select concat((select c from ch where n = 1), 'z')",
            vec![some(&["yz"])],
        ),
        (
            "select c like 'y', c = 'y  ', c like 'y%' from ch where n = 1",
            vec![some(&["1", "0", "1"])],
        ),
        (
            "select concat(c, 'z') from ch group by c order by 1",
            vec![some(&["abz"]), some(&["yz"])],
        ),
        (
            "select concat(max(c), 'z'), concat(min(c), 'z') from ch",
            vec![some(&["yz", "abz"])],
        ),
        (
            "select concat(x, 'z') from (select c x from ch where n = 1) d",
            vec![some(&["yz"])],
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_column_definition_is_mysql_s() {
    use crate::e2e_mysqlwire_column_meta_920::defs;
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table cd (c char(3), vb varbinary(4), bn binary(3), dt datetime(3))",
    );
    exec_ok(
        &mut s,
        "insert into cd values ('y', 'vv', 'b', '2024-01-02 03:04:05.123')",
    );
    // type, length, flags and decimals, as MySQL 9.7 answers them
    let def = |s: &mut _, sql: &str| -> Vec<(u8, u32, u16, u8)> {
        defs(s, sql)
            .into_iter()
            .map(|d| (d.3, d.2, d.4, d.5))
            .collect()
    };
    let (binary, not_null) = (0x80, 0x01);
    let want = [(0xfe, 12, 0, 0), (0xfd, 4, binary, 0), (0xfe, 3, binary, 0)];
    assert_eq!(def(&mut s, "select c, vb, bn from cd"), want);
    let type_len = |s: &mut _, sql: &str| -> Vec<(u8, u32)> {
        def(s, sql).into_iter().map(|d| (d.0, d.1)).collect()
    };
    for sql in [
        "select * from cd",
        "select cd.* from cd",
        "select vb, count(*) from cd group by vb",
    ] {
        let got = type_len(&mut s, sql);
        assert!(got.contains(&(0xfd, 4)), "{sql}: {got:?}");
    }
    let extremes = "select max(vb), min(bn) from cd";
    assert_eq!(type_len(&mut s, extremes), [(0xfd, 4), (0xfe, 3)]);
    let got = def(&mut s, "select (select dt from cd) a, (select c from cd) b");
    assert_eq!((got[0].0, got[0].1, got[0].3), (0x0c, 23, 3));
    assert_eq!(got[1].2 & not_null, 0, "a subquery may be NULL");
}
