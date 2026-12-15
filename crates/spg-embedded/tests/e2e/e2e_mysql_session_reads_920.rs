//! The values a MySQL trigger read from its session travel with each
//! statement, including when several statements commit together.

use crate::e2e_mysql_session_replay_920::{
    MYSQL, Scratch, TX_PARTS, assert_logged, crash_reads_the_same, open, read, restored, run,
};
use spg_embedded::{Database, Value};
use std::path::Path;

const SELECT: &str = "SELECT n, v, label FROM k ORDER BY n";
const SESSION_READS: u8 = 0x1a;

fn database(path: &Path) -> Database {
    let mut db = open(path);
    run(
        &mut db,
        &[
            MYSQL,
            "CREATE TABLE k (n int, v varchar(20), label varchar(30))",
            "CREATE TRIGGER t BEFORE INSERT ON k FOR EACH ROW SET NEW.v = @v",
            "SET @v = 'held'",
        ],
    );
    db
}

#[test]
fn an_autocommit_statement_replays_with_its_session_read() {
    let path = Scratch::new("one-read");
    let mut db = database(&path.db());
    db.checkpoint().unwrap();
    run(&mut db, &["INSERT INTO k (n) VALUES (1)"]);
    assert_logged(&path.db(), &[SESSION_READS]);
    crash_reads_the_same(db, &path.db(), &[SELECT], &["1|held|NULL"]);
}

#[test]
fn a_one_statement_transaction_replays_with_its_session_read() {
    let path = Scratch::new("one-tx-read");
    let mut db = database(&path.db());
    run(
        &mut db,
        &["BEGIN", "INSERT INTO k (n) VALUES (1)", "COMMIT"],
    );
    assert_logged(&path.db(), &[TX_PARTS]);
    crash_reads_the_same(db, &path.db(), &[SELECT], &["1|held|NULL"]);
}

#[test]
fn each_transaction_statement_keeps_its_own_session_read() {
    let path = Scratch::new("two-tx-reads");
    let mut db = database(&path.db());
    run(
        &mut db,
        &[
            "BEGIN",
            "INSERT INTO k (n) VALUES (1)",
            "SET @v = 'second'",
            "INSERT INTO k (n) VALUES (2)",
            "COMMIT",
        ],
    );
    assert_logged(&path.db(), &[TX_PARTS]);
    crash_reads_the_same(db, &path.db(), &[SELECT], &["1|held|NULL\n2|second|NULL"]);
}

#[test]
fn a_printed_transaction_statement_keeps_its_session_read() {
    let path = Scratch::new("printed-tx-read");
    let mut db = database(&path.db());
    run(&mut db, &["BEGIN", "INSERT INTO k (n) VALUES (1)"]);
    let insert = db
        .prepare("INSERT INTO k (n, label) VALUES ($1, $2)")
        .unwrap();
    db.execute_prepared(&insert, &[Value::Int(2), Value::text(r"a\b")])
        .unwrap();
    run(&mut db, &["COMMIT"]);
    assert_logged(&path.db(), &[TX_PARTS]);
    crash_reads_the_same(db, &path.db(), &[SELECT], &["1|held|NULL\n2|held|a\\b"]);
}

#[test]
fn a_point_in_time_restore_reads_a_transaction_without_a_statement_clock() {
    let path = Scratch::new("restore-tx-read");
    let mut db = database(&path.db());
    run(
        &mut db,
        &["BEGIN", "INSERT INTO k (n) VALUES (1)", "COMMIT"],
    );
    assert_eq!(read(&mut db, SELECT), "1|held|NULL");
    let [at_time, reverted] = restored(&path.db(), &[SELECT]);
    assert_eq!(at_time, ["1|held|NULL"]);
    assert_eq!(reverted, at_time);
}
