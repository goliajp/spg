//! 9.2.0 — what a REPEATABLE READ or SERIALIZABLE transaction writes
//! through a view into its base table, or into a child table through ON
//! DELETE / ON UPDATE CASCADE, is kept by its COMMIT and is still there
//! after the server is killed, and after a checkpoint and another kill.
//! The answers are PostgreSQL 18.6's for the same statements.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::unique_dir;

const SETUP: &[(&str, &str)] = &[
    ("CREATE TABLE b (id int PRIMARY KEY, v int)", ""),
    ("CREATE VIEW vb AS SELECT id, v FROM b", ""),
    ("CREATE TABLE pp (k int PRIMARY KEY)", ""),
    (
        "CREATE TABLE cc (id int PRIMARY KEY, k int \
         REFERENCES pp (k) ON DELETE CASCADE ON UPDATE CASCADE)",
        "",
    ),
    // a child without a key is logged row by row in another way
    (
        "CREATE TABLE cn (k int REFERENCES pp (k) ON DELETE CASCADE ON UPDATE CASCADE)",
        "",
    ),
    ("INSERT INTO pp VALUES (1), (2), (3), (4)", ""),
    ("INSERT INTO cc VALUES (1, 1), (2, 2), (3, 3), (4, 4)", ""),
    ("INSERT INTO cn VALUES (1), (2), (3), (4)", ""),
];

const REPEATABLE_READ: &[(&str, &str)] = &[
    ("BEGIN ISOLATION LEVEL REPEATABLE READ", ""),
    ("INSERT INTO vb VALUES (1, 10)", ""),
    ("INSERT INTO vb VALUES (2, 20)", ""),
    ("UPDATE vb SET v = 11 WHERE id = 1", ""),
    ("DELETE FROM vb WHERE id = 2", ""),
    ("DELETE FROM pp WHERE k = 1", ""),
    ("UPDATE pp SET k = 20 WHERE k = 2", ""),
    ("SELECT * FROM b ORDER BY id", "1|11"),
    ("SELECT * FROM cc ORDER BY id", "2|20\n3|3\n4|4"),
    ("COMMIT", ""),
];

const SERIALIZABLE: &[(&str, &str)] = &[
    ("BEGIN ISOLATION LEVEL SERIALIZABLE", ""),
    ("INSERT INTO vb VALUES (4, 40)", ""),
    ("DELETE FROM pp WHERE k = 3", ""),
    ("UPDATE pp SET k = 40 WHERE k = 4", ""),
    ("COMMIT", ""),
];

const KEPT: &[(&str, &str)] = &[
    ("SELECT * FROM b ORDER BY id", "1|11\n4|40"),
    ("SELECT * FROM cc ORDER BY id", "2|20\n4|40"),
    ("SELECT * FROM cn ORDER BY k", "20\n40"),
    ("SELECT * FROM pp ORDER BY k", "20\n40"),
];

#[test]
fn view_and_cascade_writes_survive_commit_and_kill() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, SETUP);
    check(&mut s, REPEATABLE_READ);
    check(&mut s, SERIALIZABLE);
    check(&mut s, KEPT);
    let mut child = across_restarts(&dir, child, |s| check(s, KEPT));
    child.kill().unwrap();
    child.wait().unwrap();
}
