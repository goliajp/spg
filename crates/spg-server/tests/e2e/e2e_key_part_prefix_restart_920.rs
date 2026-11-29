//! 9.2.0 — a MySQL index keeps the prefix of each key part after the first
//! across a crash and across a checkpoint's image. The answers are MySQL
//! 9.7's.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_scalar};
use crate::e2e_table_locks_920::unique_dir;

const SUB_PARTS: &str = "SELECT GROUP_CONCAT(CONCAT(index_name, seq_in_index, ':', \
    COALESCE(sub_part, '-')) ORDER BY index_name, seq_in_index) \
    FROM information_schema.statistics WHERE table_name = 'p'";

#[test]
fn each_key_parts_prefix_survives_a_restart() {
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
        "CREATE TABLE p (a varchar(10), b int, KEY k (b, a(3)))",
    );
    exec_ok(&mut my, "ALTER TABLE p ADD UNIQUE KEY u (b, a(2))");
    let want = "k1:-,k2:3,u1:-,u2:2";
    assert_eq!(query_scalar(&mut my, SUB_PARTS), want);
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
            query_scalar(&mut my, SUB_PARTS),
            want,
            "checkpoint {checkpoint}"
        );
    }
}
