//! 9.2.0 — a MySQL CHECK constraint's name, chosen when it was made, is the
//! one a violation reports with MySQL 9.7's errno and words, before and
//! after a crash.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_check_violation_names_mysqls_constraint() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(&mut my, "CREATE TABLE z (a int CHECK (a > 0), b int)");
    exec_ok(&mut my, "ALTER TABLE z ADD CHECK (b > 0)");
    let want = (
        3819,
        "HY000".to_string(),
        "Check constraint 'z_chk_2' is violated.".to_string(),
    );
    assert_eq!(err_of(&mut my, "INSERT INTO z VALUES (1, 0)"), want);
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    assert_eq!(err_of(&mut my, "INSERT INTO z VALUES (1, 0)"), want);
}
