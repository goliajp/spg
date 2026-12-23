//! A MySQL UNIQUE key on a column's prefix compares it by the column's
//! collation, as MySQL 9.7.2 does. 9.1.0 compared it by its bytes, and the
//! rows it took come back from its log.
//!
//! `mysql-prefixed-unique/910-wal` is what release 9.1.0
//! (`goliakk/spg:9.1.0`, run with `SPG_WAL_ROW_REDO=0`) left when killed
//! after these statements on its MySQL port, with the rows it answered:
//!
//! ```text
//!   CREATE TABLE q (id INT PRIMARY KEY, s VARCHAR(40), UNIQUE KEY k (s(3)))
//!   INSERT INTO q VALUES (1, 'fooX')
//!   INSERT INTO q VALUES (2, 'FOOY'), (3, 'bar')
//!   INSERT IGNORE INTO q VALUES (4, 'Foo'), (5, 'foo')                     one row
//!   UPDATE q SET s = 'BAR' WHERE id = 1
//!   INSERT INTO q VALUES (6, 'BaR') ON DUPLICATE KEY UPDATE id = 60        6 BaR
//!   INSERT INTO q VALUES (7, 'barZ') ON DUPLICATE KEY UPDATE id = 30       3 to 30
//!   REPLACE INTO q VALUES (8, 'BaRe')                                      for 6
//!   CREATE DATABASE d2
//!   CREATE TABLE d2.r (id INT PRIMARY KEY, s TEXT, UNIQUE KEY k (s(3)))      after USE d2
//!   INSERT INTO r VALUES (1, 'fooX'), (2, 'FOOY')
//! ```

use std::path::Path;
use std::time::Duration;

use crate::common;
use crate::e2e_mysql_nonstrict_update_null_920::{crash, rows, start};
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

const ROWS: &str = "SELECT id, s FROM q ORDER BY id";

#[test]
fn replay_910_rows_a_folded_prefix_refuses() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/mysql-prefixed-unique/910-wal");
    for row_redo in ["0", "1"] {
        let dir = unique_dir();
        crate::e2e_comments_920::copy_dir(&fixture, &dir);
        let (guard, mut s) = start(&dir, row_redo);
        assert_eq!(
            rows(&mut s, ROWS),
            ["1|BAR", "2|FOOY", "4|Foo", "8|BaRe", "30|bar"]
        );
        // a new row is held to the collation, and an old one can still change
        let (code, _, message) = err_of(&mut s, "INSERT INTO q VALUES (9, 'foo')");
        assert_eq!(
            (code, message.as_str()),
            (1062, "Duplicate entry 'foo' for key 'q.k'")
        );
        for sql in [
            "UPDATE q SET id = 40 WHERE id = 4",
            "UPDATE q SET s = 'quxA' WHERE id = 30",
            "BEGIN",
            "UPDATE q SET id = 20 WHERE id = 2",
            "UPDATE q SET id = 21 WHERE id = 20",
            "COMMIT",
            "USE d2",
            "BEGIN",
            "UPDATE r SET id = 20 WHERE id = 2",
            "COMMIT",
        ] {
            exec_ok(&mut s, sql);
        }
        crash(guard);
        let (_guard, mut s) = start(&dir, row_redo);
        assert_eq!(
            rows(&mut s, ROWS),
            ["1|BAR", "8|BaRe", "21|FOOY", "30|quxA", "40|Foo"],
            "SPG_WAL_ROW_REDO={row_redo}"
        );
        assert_eq!(
            rows(&mut s, "SELECT id, s FROM d2.r ORDER BY id"),
            ["1|fooX", "20|FOOY"]
        );
    }
}

/// Release 9.1.0 asked the B-tree of a key that a folding column leads and
/// an expression follows for the folded value, which the tree holds
/// unfolded, and took rows the key refuses. `folded-lead/910-wal` is of:
///
/// ```text
///   CREATE TABLE x (id INT, s VARCHAR(20), t VARCHAR(20))      on its MySQL port
///   CREATE UNIQUE INDEX ux ON x (s, lower(t))
///   INSERT INTO x VALUES (1,'Foo','a')
///   INSERT INTO x VALUES (2,'Foo','a')
///   INSERT INTO x VALUES (3,'Foo','a') ON CONFLICT DO NOTHING
///   INSERT INTO x VALUES (4,'foo','a') ON CONFLICT DO NOTHING
///   INSERT INTO x VALUES (5,'bar','b')
/// ```
#[test]
fn a_key_led_by_a_folding_column_replays_as_910() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/folded-lead/910-wal");
    for row_redo in ["0", "1"] {
        let dir = unique_dir();
        crate::e2e_comments_920::copy_dir(&fixture, &dir);
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .env("SPG_WAL_ROW_REDO", row_redo)
            .with_pgwire()
            .spawn();
        let _guard = common::ChildGuard(raw);
        let mut s = connect(&addrs.pgwire.expect("pgwire addr"));
        let rows = "SELECT id, s, t FROM x ORDER BY id";
        let kept = ["1|Foo|a", "2|Foo|a", "3|Foo|a", "4|foo|a", "5|bar|b"];
        assert_eq!(ok(&mut s, rows), kept, "SPG_WAL_ROW_REDO={row_redo}");
        // SPG's own rule: no MySQL or PostgreSQL statement builds this index,
        // so no other server answers here
        let refused = q(&mut s, "INSERT INTO x VALUES (6,'FOO','a')").unwrap_err();
        assert!(refused.starts_with("23505 "), "{refused}");
        for sql in [
            "INSERT INTO x VALUES (7,'foo','a') ON CONFLICT DO NOTHING",
            "INSERT INTO x VALUES (8,'baz','a')",
        ] {
            ok(&mut s, sql);
        }
        assert_eq!(ok(&mut s, rows)[5..], ["8|baz|a"]);
    }
}

/// MySQL 9.7.2's second INSERT waits for the first transaction and is then
/// refused.
#[test]
fn a_prefix_another_transaction_holds_is_waited_for() {
    let (raw, addrs) = common::ServerBuilder::new().with_mysqlwire().spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.mysqlwire.expect("mysqlwire addr");
    let (mut a, mut b) = (auth_open_mode(&addr), auth_open_mode(&addr));
    exec_ok(
        &mut a,
        "CREATE TABLE w (id INT, s TEXT, UNIQUE KEY k (s(3)))",
    );
    exec_ok(&mut a, "BEGIN");
    exec_ok(&mut a, "INSERT INTO w VALUES (1, 'zedA')");
    let second = std::thread::spawn(move || err_of(&mut b, "INSERT INTO w VALUES (2, 'ZEDB')"));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!second.is_finished());
    exec_ok(&mut a, "COMMIT");
    let (code, _, message) = second.join().unwrap();
    assert_eq!(
        (code, message.as_str()),
        (1062, "Duplicate entry 'ZED' for key 'w.k'")
    );
    assert_eq!(rows(&mut a, "SELECT id, s FROM w"), ["1|zedA"]);
}
