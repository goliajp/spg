//! 9.2.0 — `pg_stat_user_tables` counts a table's writes under the table
//! itself. Writes to a table of a database made by CREATE DATABASE were
//! counted under the datadir's own table of the same name, so the one read
//! 0 and the other the sum of both; dropping either cleared the datadir's.
//! Expected values are PostgreSQL 18.6's.

use std::io::Write;

use crate::e2e_database_listing_900::open;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

const STATS: &str = "SELECT schemaname, relname, n_tup_ins, n_tup_upd, n_tup_del \
                     FROM pg_stat_user_tables ORDER BY 1, 2";

#[test]
fn each_database_counts_its_own_tables_writes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE DATABASE sd2",
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1)",
        "CREATE SCHEMA s",
        "CREATE TABLE s.u (a int)",
        "INSERT INTO s.u VALUES (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut d = open(&addr, "sd2");
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "UPDATE t SET a = 9 WHERE a = 1",
        "DELETE FROM t WHERE a = 2",
        "CREATE TABLE gone (a int)",
        "INSERT INTO gone VALUES (1)",
        "DROP TABLE gone",
    ] {
        ok(&mut d, sql);
    }
    assert_eq!(one(&mut d, STATS), "public|t|3|1|1");
    assert_eq!(one(&mut s, STATS), "public|t|1|0|0,s|u|2|0|0");
    d.write_all(&[b'X', 0, 0, 0, 4]).unwrap();
    // the closed session may take a moment to leave the server's list
    let renamed = (0..50).any(|_| {
        let done = q(&mut s, "ALTER DATABASE sd2 RENAME TO sd3").is_ok();
        if !done {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        done
    });
    assert!(renamed, "the rename never got past the closed session");
    let mut d = open(&addr, "sd3");
    assert_eq!(one(&mut d, STATS), "public|t|3|1|1");
    ok(&mut d, "DROP TABLE t");
    ok(&mut d, "CREATE TABLE t (a int)");
    assert_eq!(
        one(
            &mut d,
            "SELECT n_tup_ins, n_mod_since_analyze FROM pg_stat_user_tables"
        ),
        "0|0"
    );
    assert_eq!(one(&mut s, STATS), "public|t|1|0|0,s|u|2|0|0");
    child.kill().unwrap();
    child.wait().unwrap();
}
