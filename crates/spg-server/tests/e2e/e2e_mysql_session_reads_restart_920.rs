//! 9.2.0 — a statement logged as its text that reads its session (`@v`,
//! `LAST_INSERT_ID()`, `ROW_COUNT()`, `CONNECTION_ID()`), itself or in a
//! trigger, stores after a crash what it stored before. A checkpoint cuts
//! the statements that gave the session those values from the log, and a
//! recovery then ran the statement with none of them: `@v` was NULL.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn start(dir: &std::path::Path) -> (std::process::Child, String, TcpStream) {
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let s = auth_open_mode(&addrs.mysqlwire.unwrap());
    (child, addrs.pgwire.unwrap(), s)
}

const READ: [&str; 5] = [
    "select * from keyed order by id",
    "select * from bare order by n",
    "select * from plain order by n",
    "select * from mine order by n",
    "select * from own",
];

/// Writes through `write` behind a checkpoint, crashes, and finds the same rows.
fn kept(write: impl Fn(&mut TcpStream, &str)) -> Vec<Vec<Vec<Option<String>>>> {
    let dir = unique_dir();
    let (mut child, pg, mut s) = start(&dir);
    for sql in [
        "create table src (id int primary key auto_increment, v int)",
        "create table keyed (id int primary key, v varchar(20), l int, r int, c int)",
        "create table bare (n int, v varchar(20), l int, r int, c int)",
        "create table plain (n int, v varchar(20), l int, c int)",
        "create table mine (n int, v datetime(6), d decimal(10,3), j varchar(20))",
        "create trigger k before insert on keyed for each row set new.v = @v, \
         new.l = last_insert_id(), new.r = row_count(), new.c = connection_id()",
        "create trigger b before insert on bare for each row set new.v = concat(@v, @none is null), \
         new.l = last_insert_id(), new.r = row_count(), new.c = connection_id()",
        "create table own (n int, a int, b int, c int)",
        "create trigger o before insert on own for each row set new.a = last_insert_id(), \
         new.b = last_insert_id(9), new.c = last_insert_id()",
        "insert into src values (40, 1)",
        "set @v = 'héld', @t = cast('2026-01-02 03:04:05.678901' as datetime(6)), @d = 1.250",
        "insert into src (v) values (1), (2)",
    ] {
        exec_ok(&mut s, sql);
    }
    ok(&mut connect(&pg), "CHECKPOINT");
    write(&mut s, &pg);
    let before: Vec<_> = READ.iter().map(|sql| query_rows(&mut s, sql)).collect();
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, _, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, before) in READ.iter().zip(&before) {
        assert_eq!(&query_rows(&mut s, sql), before, "{sql}");
    }
    before
}

const WRITES: [&str; 6] = [
    "insert into keyed (id) values (1), (2)",
    "insert into bare (n) values (1)",
    "insert into bare (n) values (2)",
    "insert into plain select 1, @v, last_insert_id(), connection_id()",
    "insert into mine select 1, @t, @d, @v",
    "update plain set v = concat(v, '+', @v) where n = 1",
];

fn check(rows: &[Vec<Vec<Option<String>>>]) {
    let text = |t: usize, r: usize, c: usize| rows[t][r][c].as_deref();
    assert_eq!(text(0, 0, 1), Some("héld"));
    assert_eq!(text(0, 1, 2), Some("41"));
    assert_eq!(text(1, 0, 1), Some("héld1"));
    // the insert before it wrote two rows, then one
    assert_eq!((text(1, 0, 3), text(1, 1, 3)), (Some("2"), Some("1")));
    assert_eq!(text(2, 0, 1), Some("héld+héld"));
    assert_eq!(text(3, 0, 1), Some("2026-01-02 03:04:05.678901"));
    assert_eq!(text(3, 0, 2), Some("1.250"));
}

#[test]
fn what_a_statement_read_of_its_session_outlives_a_checkpoint() {
    check(&kept(|s, _| WRITES.iter().for_each(|sql| exec_ok(s, sql))));
}

#[test]
fn in_a_transaction_too() {
    check(&kept(|s, _| {
        exec_ok(s, "begin");
        WRITES.iter().for_each(|sql| exec_ok(s, sql));
        exec_ok(s, "commit");
    }));
}

#[test]
fn in_a_transaction_a_checkpoint_falls_in_too() {
    check(&kept(|s, pg| {
        exec_ok(s, "begin");
        WRITES.iter().for_each(|sql| exec_ok(s, sql));
        ok(&mut connect(pg), "CHECKPOINT");
        exec_ok(s, "commit");
    }));
}

#[test]
fn a_value_the_statement_gives_itself_is_read_after_it() {
    let rows = kept(|s, _| {
        for sql in [
            "insert into plain select 1, 'x', last_insert_id(), 0 \
             union all select 2, 'y', last_insert_id(7), 0 \
             union all select 3, 'z', last_insert_id(), 0",
            "insert into own (n) values (1)",
            "set @v = 'later'",
            "insert into plain select 4, @v, last_insert_id(), 0",
        ] {
            exec_ok(s, sql);
        }
    });
    let read: Vec<_> = rows[2].iter().map(|r| r[2].as_deref().unwrap()).collect();
    assert_eq!(read, ["41", "7", "7", "7"]);
    assert_eq!(rows[2][3][1].as_deref(), Some("later"));
    let own: Vec<_> = rows[4][0].iter().map(|v| v.as_deref().unwrap()).collect();
    assert_eq!(own, ["1", "7", "9", "9"]);
}
