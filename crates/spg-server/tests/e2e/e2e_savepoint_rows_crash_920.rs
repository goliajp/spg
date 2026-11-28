//! 9.2.0 — a committed transaction that took a savepoint back survives a
//! crash. A transaction is logged as its rows until a statement its rows
//! cannot say, and the SAVEPOINT was not logged: when a later statement
//! made the transaction log statements, recovery met `ROLLBACK TO a` with
//! no savepoint `a`, failed the transaction and dropped it, rows written
//! before the savepoint and after the ROLLBACK TO included. A SAVEPOINT
//! now ends row logging, as 9.1.0 logged every transaction. The answers
//! are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::unique_dir;

const DUP: &str = "ERROR:  23505: duplicate key value violates unique constraint \"u_v_key\"";

const RUN: &[(&str, &str)] = &[
    ("CREATE TABLE u (k int PRIMARY KEY, v int UNIQUE)", ""),
    ("INSERT INTO u VALUES (1, 1)", ""),
    ("BEGIN", ""),
    ("INSERT INTO u VALUES (2, 2)", ""),
    ("SAVEPOINT a", ""),
    ("INSERT INTO u VALUES (3, 3)", ""),
    ("UPDATE u SET v = 10 WHERE k = 1", ""),
    ("INSERT INTO u VALUES (9, 2)", DUP),
    ("ROLLBACK TO a", ""),
    ("INSERT INTO u VALUES (4, 4)", ""),
    ("SAVEPOINT b", ""),
    ("DELETE FROM u WHERE k = 2", ""),
    ("RELEASE b", ""),
    ("COMMIT", ""),
    ("BEGIN", ""),
    ("INSERT INTO u VALUES (6, 6)", ""),
    ("SAVEPOINT c", ""),
    ("UPDATE u SET v = 60 WHERE k = 6", ""),
    ("ROLLBACK TO c", ""),
    ("COMMIT", ""),
    // a table with no key logs its writes as statements from the first one
    ("CREATE TABLE w (v int UNIQUE)", ""),
    ("INSERT INTO w VALUES (1)", ""),
    ("BEGIN", ""),
    ("INSERT INTO u VALUES (5, 5)", ""),
    ("SAVEPOINT e", ""),
    ("INSERT INTO u VALUES (10, 10)", ""),
    (
        "INSERT INTO w VALUES (1)",
        "ERROR:  23505: duplicate key value violates unique constraint \"w_v_key\"",
    ),
    ("ROLLBACK TO e", ""),
    ("INSERT INTO w VALUES (4)", ""),
    ("COMMIT", ""),
    // the failed statement is the transaction's first write
    ("BEGIN", ""),
    ("SAVEPOINT d", ""),
    ("INSERT INTO u VALUES (7, 1)", DUP),
    ("ROLLBACK TO d", ""),
    ("INSERT INTO u VALUES (8, 8)", ""),
    ("COMMIT", ""),
];

const KEPT: &[(&str, &str)] = &[
    (
        "SELECT string_agg(k || ':' || v, ',' ORDER BY k) FROM u",
        "1:1,4:4,5:5,6:6,8:8",
    ),
    ("SELECT string_agg(v::text, ',' ORDER BY v) FROM w", "1,4"),
];

#[test]
fn a_transaction_that_took_a_savepoint_back_survives_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, RUN);
    let mut child = across_restarts(&dir, child, |s| check(s, KEPT));
    child.kill().unwrap();
    child.wait().unwrap();
}
