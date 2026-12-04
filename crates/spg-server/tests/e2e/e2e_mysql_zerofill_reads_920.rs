//! 9.2.0 — a ZEROFILL column reads as MySQL 9.7.4 prints it: `int(5)
//! zerofill` holding 7 is `00007`, read directly, through a derived table, a
//! WITH query, a view, MAX in a grouped query, and wherever a function takes
//! it as a string (`concat(z)`, `length(z)` 5, `cast(z as char)`); a value
//! wider than the column stays whole, and where the number is taken
//! (`z + 0`, `hex(z)`, `coalesce(z, 0)`, a UNION) it is 7. SPG kept the
//! declaration but read every one as 7. The PostgreSQL wire reads the number.

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows};

const TABLE: &str = "create table zf (z int(5) zerofill, d decimal(6,2) zerofill, \
     b bigint zerofill, t tinyint(3) unsigned zerofill, f float zerofill, \
     g float(7,3) zerofill, h double zerofill)";
const ROWS: &str = "insert into zf values (7, 1.5, 42, 3, 1.5, 1.5, 2.25), \
     (1234567, 12.25, 1, 255, 2, 2, 3)";

fn one(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    let rows = query_rows(s, sql);
    assert_eq!(rows.len(), 1, "{sql}: {rows:?}");
    rows[0]
        .iter()
        .map(|c| c.clone().unwrap_or_else(|| "NULL".into()))
        .collect()
}

fn column(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| r[0].clone().unwrap_or_else(|| "NULL".into()))
        .collect()
}

fn spawn(dir: &std::path::Path) -> (common::ChildGuard, common::ServerAddrs) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    (common::ChildGuard(raw), addrs)
}

fn reads(s: &mut std::net::TcpStream) {
    assert_eq!(
        one(s, "select * from zf where z = 7"),
        [
            "00007",
            "0001.50",
            "00000000000000000042",
            "003",
            "0000000001.5",
            "001.500",
            "0000000000000000002.25"
        ]
    );
    assert_eq!(
        column(s, "select z from zf order by z"),
        ["00007", "1234567"]
    );
    assert_eq!(
        one(
            s,
            "select concat(z), concat(d), length(z), z + 0, cast(z as char), lpad(t, 5, 'x'), \
             hex(z), cast(z as char(3)), z like '000%', concat_ws(',', z, z), elt(1, z), \
             coalesce(z, 0), upper(z), concat(g), concat(h) from zf where z = 7"
        ),
        [
            "00007",
            "0001.50",
            "5",
            "7",
            "00007",
            "xx003",
            "7",
            "000",
            "1",
            "00007,00007",
            "00007",
            "7",
            "00007",
            "001.500",
            "0000000000000000002.25"
        ]
    );
    assert_eq!(
        one(
            s,
            "select concat(z), length(z), concat(t) from zf where z > 100"
        ),
        ["1234567", "7", "255"]
    );
    for sql in [
        "select x.z, concat(x.z) from (select z from zf) x order by 1",
        "with c as (select z from zf) select z, concat(z) from c order by 1",
        "select z, concat(z) from zv order by 1",
    ] {
        let rows: Vec<String> = (query_rows(s, sql).into_iter())
            .map(|r| {
                r.into_iter()
                    .map(Option::unwrap)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect();
        assert_eq!(rows, ["00007|00007", "1234567|1234567"], "{sql}");
    }
    assert_eq!(
        column(s, "select max(z) from zf group by d order by 1"),
        ["00007", "1234567"]
    );
    assert_eq!(
        column(s, "select z from zf union select 1 order by 1"),
        ["1", "7", "1234567"]
    );
    assert_eq!(
        column(s, "select z from zf where concat(z) = '00007'"),
        ["00007"]
    );
}

#[test]
fn zerofill_columns_read_padded_on_the_mysql_wire_only() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let (mut guard, addrs) = spawn(&dir);
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "zfdb");
    for sql in [TABLE, ROWS, "create view zv as select z from zf"] {
        exec_ok(&mut s, sql);
    }
    reads(&mut s);
    let create = one(&mut s, "show create table zf")[1].clone();
    for part in [
        "`z` int(5) unsigned zerofill DEFAULT NULL",
        "`d` decimal(6,2) unsigned zerofill DEFAULT NULL",
        "`g` float(7,3) unsigned zerofill DEFAULT NULL",
    ] {
        assert!(create.contains(part), "{part}: {create}");
    }
    // the PostgreSQL wire reads the number
    let pg_addr = addrs.pgwire.clone().expect("pg");
    let mut p = crate::e2e_database_names_920::login(&pg_addr, Some("zfdb")).unwrap();
    let pg = crate::e2e_table_locks_920::ok(
        &mut p,
        "select z, z::text, length(z::text) from zf where z = 7",
    );
    assert_eq!(pg, ["7|7|1"]);
    // a crash keeps the column, and replaying its WAL its padding
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn(&dir);
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "zfdb");
    reads(&mut s);
    assert_eq!(one(&mut s, "show create table zf")[1], create);
}

/// The column definition is MySQL's: UNSIGNED ZEROFILL, as long as the
/// width, a `FLOAT(m,d)` of `d` decimals.
#[test]
fn a_zerofill_column_is_defined_as_mysql_defines_it() {
    assert_eq!(
        crate::e2e_mysqlwire_int_lengths_920::shown_in(&[TABLE, ROWS], "select z, d, g, b from zf"),
        ["3:5UZ", "246:7UZ.2", "4:7UZ.3", "8:20UZ"]
    );
}

/// What MySQL 9.7.4 deprecates in a number column it warns of, 1681 each:
/// ZEROFILL, then an integer's width or a `FLOAT(m,d)`'s digits, then
/// UNSIGNED written on a DECIMAL or a floating point type. SPG warned of none.
#[test]
fn deprecated_number_attributes_warn_as_mysql_warns() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let (_guard, addrs) = spawn(&dir);
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "zfdb");
    let (zf, width, digits, unsigned) = ("Z", "W", "D", "U");
    let warned = |s: &mut std::net::TcpStream, sql: &str| -> Vec<&str> {
        exec_ok(s, sql);
        (query_rows(s, "show warnings").into_iter())
            .map(|w| {
                assert_eq!(w[1].as_deref(), Some("1681"), "{sql}: {w:?}");
                let m = w[2].clone().unwrap();
                match () {
                    () if m.starts_with("The ZEROFILL attribute") => zf,
                    () if m.starts_with("Integer display width") => width,
                    () if m.starts_with("Specifying number of digits") => digits,
                    () if m.starts_with("UNSIGNED for decimal") => unsigned,
                    () => panic!("{sql}: {m}"),
                }
            })
            .collect()
    };
    for (sql, want) in [
        ("create table w1 (z int(5) zerofill)", vec![zf, width]),
        (
            "create table w2 (z int(11), b boolean, y tinyint(1))",
            vec![width, width],
        ),
        (
            "create table w3 (d decimal(6,2) zerofill, f float zerofill)",
            vec![zf, zf],
        ),
        (
            "create table w4 (g float(7,3) unsigned zerofill, h double(10,2))",
            vec![zf, digits, unsigned, digits],
        ),
        (
            "create table w5 (x float unsigned, v decimal(5,2) unsigned, u int unsigned)",
            vec![unsigned, unsigned],
        ),
        ("alter table w1 modify z int(6) zerofill", vec![zf, width]),
        (
            "alter table w1 add column q smallint(4) zerofill",
            vec![zf, width],
        ),
        ("create table w6 (a int, f float(10))", vec![]),
    ] {
        assert_eq!(warned(&mut s, sql), want, "{sql}");
    }
}

/// Every statement reads a ZEROFILL column as a string padded, as MySQL
/// 9.7.4 does: an UPDATE's SET and WHERE, a DELETE's WHERE, a VALUES row,
/// ON DUPLICATE KEY UPDATE and CREATE TABLE … AS. SPG padded only SELECT and
/// INSERT … SELECT: `delete … where concat(z) = '00007'` deleted nothing and
/// `set c = concat(z)` wrote 7. The column itself stored in a string column
/// is its number, and a name in HAVING that an item aliases reads the item.
#[test]
fn zerofill_reads_as_a_string_in_every_statement() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let (_guard, addrs) = spawn(&dir);
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "zfdb");
    for sql in [
        "create table zs (id int primary key, z int(5) zerofill, c varchar(20), k int)",
        "insert into zs values (1, 7, null, 0), (2, 123456, null, 0), (3, 42, null, 0)",
        "create table t (id int primary key auto_increment, c varchar(20))",
        "create table g (g float(7,3) zerofill)",
        "insert into g values (1234.567), (1.5)",
    ] {
        exec_ok(&mut s, sql);
    }
    let s = &mut s;
    exec_ok(s, "update zs set c = concat(z) where id = 1");
    assert_eq!(one(s, "select c from zs where id = 1"), ["00007"]);
    exec_ok(s, "update zs set k = 1 where concat(z) = '00042'");
    assert_eq!(column(s, "select id from zs where k = 1"), ["3"]);
    exec_ok(s, "delete from zs where concat(z) = '00007'");
    assert_eq!(column(s, "select id from zs order by id"), ["2", "3"]);
    exec_ok(s, "insert into zs values (1, 7, null, 0)");
    exec_ok(
        s,
        "insert into t(c) values ((select concat(z) from zs where id = 1))",
    );
    assert_eq!(column(s, "select c from t"), ["00007"]);
    exec_ok(
        s,
        "insert into zs (id, z) values (1, 9) on duplicate key update c = concat(z)",
    );
    assert_eq!(
        one(s, "select z, c from zs where id = 1"),
        ["00007", "00007"]
    );
    exec_ok(
        s,
        "create table ct as select concat(z) cz from zs where id = 3",
    );
    assert_eq!(column(s, "select cz from ct"), ["00042"]);
    exec_ok(s, "create view v as select concat(z) c from zs");
    assert_eq!(
        column(s, "select c from v order by c"),
        ["00007", "00042", "123456"]
    );
    // stored in a string column, the column is its number
    exec_ok(s, "update zs set c = z where id = 3");
    exec_ok(s, "insert into t(c) select z from zs where id = 3");
    assert_eq!(one(s, "select c from zs where id = 3"), ["42"]);
    assert_eq!(column(s, "select c from t order by id"), ["00007", "42"]);
    // a FLOAT(m,d) reads its d places, directly or as a string
    assert_eq!(
        column(s, "select concat(g, '|', length(g)) from g order by g"),
        ["001.500|7", "1234.567|8"]
    );
    assert_eq!(
        column(s, "select g from g order by g"),
        ["001.500", "1234.567"]
    );
    // HAVING reads the item `z` aliases; a function in ORDER BY the column
    assert_eq!(
        column(s, "select z + 0 as z from zs having concat(z) = '42'"),
        ["42"]
    );
    // grouped by the column, HAVING reads the column (MySQL warns 1052)
    assert_eq!(
        column(
            s,
            "select z + 1 as z from zs group by z having length(z) = 2"
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        column(s, "select z + 0 as z from zs order by concat(z)"),
        ["7", "42", "123456"]
    );
}
