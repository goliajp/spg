//! 9.2.0 — two transactions altering one table: the second waits for the
//! first, then works on the table the first committed, and both changes
//! stand.
//!
//! PostgreSQL 18.6 (measured): session A adds `UNIQUE (a)` and an index in
//! a transaction; session B's `ALTER TABLE … ADD CHECK` waits until A
//! commits, then runs; the table ends with both constraints, both indexes
//! and B's new column. The published 9.1.0 kept A's changes and lost B's.
//! This tree waited correctly and then altered the copy of the database it
//! had taken before the wait, so its COMMIT put A's constraint and index
//! out of the database while A's COMMIT had said COMMIT.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::time::Duration;

fn catalog(addr: &str) -> [String; 3] {
    let mut s = connect(addr);
    [
        "SELECT string_agg(conname, ',' ORDER BY conname) FROM pg_constraint \
         WHERE conrelid = 't'::regclass AND contype <> 'n'",
        "SELECT string_agg(indexrelid::regclass::text, ',' ORDER BY 1) FROM pg_index \
         WHERE indrelid = 't'::regclass",
        "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
         WHERE attrelid = 't'::regclass AND attnum > 0",
    ]
    .map(|sql| ok(&mut s, sql).join(""))
}

/// `first` runs in B's transaction before the ALTER that waits: nothing,
/// or DDL on another table, which gives B its copy of the database before
/// A commits.
fn both_changes_stand(first: Option<&str>) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _server = crate::common::ChildGuard(child);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE t (a int, b int)");
    ok(&mut a, "CREATE TABLE other (x int)");
    let mut b = connect(&addr);
    ok(&mut b, "BEGIN");
    if let Some(sql) = first {
        ok(&mut b, sql);
    }
    ok(&mut a, "BEGIN");
    ok(&mut a, "ALTER TABLE t ADD CONSTRAINT t_a_uq UNIQUE (a)");
    ok(&mut a, "CREATE INDEX t_b ON t (b)");
    let waiter = std::thread::spawn(move || {
        ok(&mut b, "ALTER TABLE t ADD CONSTRAINT t_b_pos CHECK (b > 0)");
        ok(&mut b, "ALTER TABLE t ADD COLUMN c int");
        ok(&mut b, "COMMIT");
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(!waiter.is_finished(), "B's ALTER must wait for A");
    ok(&mut a, "COMMIT");
    waiter.join().unwrap();
    assert_eq!(
        catalog(&addr),
        ["t_a_uq,t_b_pos", "t_a_uq,t_b", "a,b,c"].map(String::from)
    );
    let dup = q(&mut a, "INSERT INTO t (a, b) VALUES (1, 1), (1, 2)");
    assert!(
        dup.is_err_and(|e| e.starts_with("23505")),
        "A's UNIQUE holds"
    );
}

#[test]
fn an_alter_that_waited_works_on_the_table_the_other_committed() {
    both_changes_stand(None);
}

#[test]
fn so_does_one_whose_transaction_had_copied_the_database_already() {
    both_changes_stand(Some("ALTER TABLE other ADD COLUMN y int"));
}
