//! 9.2.0 — a MySQL index or constraint keeps the case of its name across a
//! crash, when the log runs the statements that made it again, and across
//! a checkpoint's image.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_scalar};
use crate::e2e_table_locks_920::unique_dir;

const NAMES: &str = "SELECT GROUP_CONCAT(index_name ORDER BY index_name) \
    FROM information_schema.statistics WHERE table_name = 'p'";

#[test]
fn a_key_keeps_its_case_across_restarts() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, mut addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE P (Id int PRIMARY KEY, U int, KEY Ka (U))",
    );
    exec_ok(&mut my, "CREATE INDEX Ix ON P (U)");
    exec_ok(&mut my, "ALTER TABLE P RENAME INDEX Ix TO Iz");
    let want = "Iz,Ka,PRIMARY";
    assert_eq!(query_scalar(&mut my, NAMES), want);
    // MySQL 9.7: 1061 for a key name taken in another case, 1091 naming the key as written
    let taken = err_of(&mut my, "CREATE INDEX ka ON P (U)");
    assert_eq!(
        (taken.0, taken.2.as_str()),
        (1061, "Duplicate key name 'ka'")
    );
    let missing = err_of(&mut my, "ALTER TABLE P DROP INDEX NOSUCH");
    assert_eq!(
        (missing.0, missing.2.as_str()),
        (1091, "Can't DROP 'NOSUCH'; check that column/key exists")
    );
    for checkpoint in [false, true] {
        if checkpoint {
            let mut s = crate::e2e_table_locks_920::connect(&addrs.pgwire.clone().expect("pgwire"));
            crate::e2e_table_locks_920::ok(&mut s, "CHECKPOINT");
        }
        let _ = guard.0.kill();
        let _ = guard.0.wait();
        (guard, addrs) = spawn();
        let mut my = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
        assert_eq!(
            query_scalar(&mut my, NAMES),
            want,
            "checkpoint {checkpoint}"
        );
    }
}
