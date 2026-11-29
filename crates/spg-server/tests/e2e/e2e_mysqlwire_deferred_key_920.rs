//! 9.2.0 — a key deferred to COMMIT that a MySQL transaction breaks.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_scalar};
use crate::e2e_table_locks_920::unique_dir;

/// A key deferred to COMMIT that a MySQL transaction breaks is MySQL's
/// duplicate-key error, quoting the row as it is stored, and nothing is
/// committed. COMMIT's replay checked the key before COMMIT's own check
/// did, and called the duplicate a serialization failure (1064 `could not
/// serialize access … Duplicate entry 'ab'`, the key as it compares).
#[test]
fn a_deferred_key_a_mysql_commit_breaks_is_a_duplicate() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE DATABASE dq",
        "USE dq",
        "CREATE TABLE dt (id int PRIMARY KEY, s varchar(10))",
    ] {
        exec_ok(&mut my, sql);
    }
    let pg = addrs.pgwire.expect("pgwire");
    let mut p = crate::e2e_database_names_920::login(&pg, Some("dq")).unwrap();
    crate::e2e_table_locks_920::ok(
        &mut p,
        "ALTER TABLE dt ADD CONSTRAINT dk UNIQUE (s) DEFERRABLE INITIALLY DEFERRED",
    );
    exec_ok(&mut my, "BEGIN");
    exec_ok(&mut my, "INSERT INTO dt VALUES (1, 'Ab'), (2, 'ab')");
    // another connection commits while it is open
    crate::e2e_table_locks_920::ok(&mut p, "INSERT INTO dt VALUES (9, 'zz')");
    assert_eq!(
        err_of(&mut my, "COMMIT"),
        (
            1062,
            "23000".to_string(),
            "Duplicate entry 'Ab' for key 'dt.dk'".to_string()
        )
    );
    assert_eq!(query_scalar(&mut my, "SELECT COUNT(*) FROM dt"), "1");
}
