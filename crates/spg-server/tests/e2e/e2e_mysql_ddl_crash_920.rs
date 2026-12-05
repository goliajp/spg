//! 9.2.0 — what MySQL DDL says of columns, tables and databases is still
//! there after a crash, and what the rules on it refuse is still refused,
//! whether it came as a query or as a prepared statement. The text a
//! prepared one was logged as had been rendered without them.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, read_packet};
use crate::e2e_mysqlwire_stmt::{send_prepare, write_packet};
use crate::e2e_table_locks_920::unique_dir;

fn prepared_ok(s: &mut TcpStream, sql: &str) {
    send_prepare(s, sql);
    let (_seq, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "prepare {sql}: {}", String::from_utf8_lossy(&ok));
    let mut p = vec![0x17];
    p.extend_from_slice(&ok[1..5]);
    p.push(0);
    p.extend_from_slice(&1u32.to_le_bytes());
    write_packet(s, 0, &p);
    let (_seq, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "execute {sql}: {}", String::from_utf8_lossy(&ok));
}

const BODY: &str = "(id int unsigned not null auto_increment comment 'key' primary key, \
    z int(5) unsigned zerofill default 7, a varchar(9) charset latin1 collate latin1_bin \
    default 'x' comment 'it''s', b mediumtext, t tinytext, e enum('p','q') default 'q', \
    d datetime(3) default current_timestamp(3) on update current_timestamp(3), \
    h int default 3 invisible, n int default (1 + 2), g int as (z + 1) virtual, \
    j int as (z * 2) stored comment 'g', c char(0), y year, bl blob default ('x'), \
    unique key u (a), key k (z, a), constraint pos check (z > 0)) \
    comment='a table' auto_increment=40 collate=utf8mb4_bin";

const ASKED: [&str; 5] = [
    "show create table q",
    "show create table p",
    "show full columns from q",
    "show create database dz",
    "select z, a, e, h, n, g, j, hex(bl) from p",
];

fn asked(s: &mut TcpStream) -> Vec<Vec<Vec<Option<String>>>> {
    ASKED.iter().map(|q| query_rows(s, q)).collect()
}

fn start(dir: &std::path::Path) -> (std::process::Child, TcpStream) {
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_mysqlwire()
        .spawn();
    (child, auth_open_mode(&addrs.mysqlwire.unwrap()))
}

#[test]
fn mysql_ddl_survives_a_crash_whole() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    exec_ok(&mut s, "create database dz collate latin1_bin");
    exec_ok(&mut s, "use dz");
    exec_ok(&mut s, &format!("create table q {BODY}"));
    prepared_ok(&mut s, &format!("create table p {BODY}"));
    for t in ["q", "p"] {
        exec_ok(&mut s, &format!("insert into {t} (a) values ('r')"));
        let alter = format!("alter table {t} alter h set visible, modify t tinyblob, comment 'b'");
        if t == "p" {
            prepared_ok(&mut s, &alter);
        } else {
            exec_ok(&mut s, &alter);
        }
    }
    let before = asked(&mut s);
    let text = |r: &Vec<Vec<Option<String>>>| r[0][1].clone().unwrap();
    assert_eq!(
        text(&before[0]),
        text(&before[1]).replacen("`p`", "`q`", 1),
        "a prepared CREATE TABLE is the same table"
    );
    for part in [
        "`z` int(5) unsigned zerofill DEFAULT '00007'",
        "`t` tinyblob",
        "COLLATE=utf8mb4_bin COMMENT='b'",
    ] {
        assert!(
            text(&before[0]).contains(part),
            "{part}: {}",
            text(&before[0])
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    exec_ok(&mut s, "use dz");
    assert_eq!(asked(&mut s), before);
    for t in ["q", "p"] {
        let too_long = format!("insert into {t} (a, t) values ('s', repeat('x', 256))");
        assert_eq!(err_of(&mut s, &too_long).0, 1406, "{t}");
        let generated = format!("insert into {t} (a, g) values ('s', 1)");
        assert_eq!(err_of(&mut s, &generated).0, 3105, "{t}");
    }
}

/// START TRANSACTION in an open transaction closed the connection, and DROP
/// DATABASE in one was refused, where MySQL commits it first.
#[test]
fn what_mysql_commits_implicitly_survives_a_crash() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    exec_ok(&mut s, "create table t (a int primary key)");
    exec_ok(&mut s, "create table k (a int)");
    let commits = [
        "start transaction",
        "begin",
        "create table made (a int)",
        "alter table made add b int",
        "create database other",
        "drop database other",
        "rename table made to renamed",
        "truncate table renamed",
        "drop table renamed",
    ];
    let mut kept = 0;
    let mut insert = |s: &mut TcpStream| {
        kept += 1;
        exec_ok(s, &format!("insert into t values ({kept})"));
        exec_ok(s, &format!("insert into k values ({kept})"));
        kept
    };
    for autocommit in ["1", "0"] {
        exec_ok(&mut s, &format!("set autocommit = {autocommit}"));
        for sql in commits {
            exec_ok(&mut s, "begin");
            insert(&mut s);
            exec_ok(&mut s, sql);
            exec_ok(&mut s, "rollback");
        }
        exec_ok(&mut s, "begin");
        insert(&mut s);
        prepared_ok(&mut s, "create table p (a int)");
        exec_ok(&mut s, "rollback");
        exec_ok(&mut s, "drop table p");
        // the DDL fails, and what it committed stays
        exec_ok(&mut s, "begin");
        insert(&mut s);
        assert_eq!(err_of(&mut s, "drop table nosuch").0, 1051);
        exec_ok(&mut s, "rollback");
    }
    for sql in [
        "set autocommit = 1",
        "set @@autocommit = on",
        "set @x = 1, autocommit = 1",
        "set sql_mode = default, autocommit = default",
    ] {
        exec_ok(&mut s, "set autocommit = 0");
        insert(&mut s);
        exec_ok(&mut s, sql);
        exec_ok(&mut s, "rollback");
        insert(&mut s);
    }
    let n = insert(&mut s);
    exec_ok(&mut s, "begin");
    exec_ok(&mut s, "insert into t values (1000)");
    exec_ok(&mut s, "insert into k values (1000)");
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for t in ["t", "k"] {
        let got = query_rows(&mut s, &format!("select a from {t} order by a"));
        let want: Vec<_> = (1..=n).map(|i| vec![Some(i.to_string())]).collect();
        assert_eq!(got, want, "{t}");
    }
}

/// The same with only keyed or only keyless tables written before the DDL:
/// the transaction is logged as its rows up to it, and the commit the DDL
/// begins with logs them.
#[test]
fn rows_a_ddl_commits_survive_a_crash_whatever_their_table() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    exec_ok(&mut s, "create table t (a int primary key)");
    exec_ok(&mut s, "create table k (a int)");
    for (n, table) in [(1, "t"), (2, "k"), (3, "t"), (4, "k")] {
        exec_ok(&mut s, "begin");
        exec_ok(&mut s, &format!("insert into {table} values ({n})"));
        exec_ok(&mut s, &format!("create table made{n} (a int)"));
        exec_ok(&mut s, "rollback");
    }
    exec_ok(&mut s, "begin");
    exec_ok(&mut s, "insert into t values (5)");
    assert_eq!(err_of(&mut s, "drop table nosuch").0, 1051);
    exec_ok(&mut s, "rollback");
    let reads = [
        "select a from t order by a",
        "select a from k order by a",
        "show tables",
    ];
    let live: Vec<_> = reads.iter().map(|q| query_rows(&mut s, q)).collect();
    assert_eq!(live[0].len(), 3, "{live:?}");
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let after: Vec<_> = reads.iter().map(|q| query_rows(&mut s, q)).collect();
    assert_eq!(after, live);
}

#[test]
fn e2e_mysql_generated_column_reads_generated_column_920() {
    let (_guard, address) = crate::e2e_mysqlwire_query::spawn();
    let mut s = crate::e2e_mysqlwire_query::auth_open_mode_with_db(&address, "il");
    exec_ok(
        &mut s,
        "create table generated_chain (a varchar(5), e int as (length(a)), \
         k varchar(20) as (cast(e as char)) stored, n int as (length(k) + e))",
    );
    exec_ok(
        &mut s,
        "insert into generated_chain (a) values ('x'), ('xyz'), (null)",
    );
    let get = |s: &mut TcpStream| {
        query_rows(
            s,
            "select e, k, n from generated_chain order by a is null, a",
        )
    };
    assert_eq!(
        get(&mut s),
        [
            [Some("1".into()), Some("1".into()), Some("2".into())],
            [Some("3".into()), Some("3".into()), Some("4".into())],
            [None, None, None],
        ]
    );
    exec_ok(&mut s, "update generated_chain set a = 'xy' where a = 'x'");
    assert_eq!(
        get(&mut s)[0],
        [Some("2".into()), Some("2".into()), Some("3".into())]
    );
}
