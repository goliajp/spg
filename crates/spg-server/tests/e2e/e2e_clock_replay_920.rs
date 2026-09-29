//! 9.2.0 — what `clock_timestamp()` answered is what recovery gives back.
//!
//! Recovery runs a logged statement again, and the wall clock it read the
//! first time was not in the log: 9.1.0 read the clock anew (a value moved
//! by the time between the crash and the restart), 9.2.0's first cut
//! answered the statement's start instead. The readings now ride the log
//! with the statement.

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

#[test]
fn clock_readings_come_back_the_same_after_a_crash() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE c (k text, t timestamptz)");
    ok(&mut s, "INSERT INTO c VALUES ('auto', clock_timestamp())");
    ok(
        &mut s,
        "INSERT INTO c SELECT 'many' || g, clock_timestamp() FROM generate_series(1, 50) g",
    );
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO c VALUES ('tx', clock_timestamp())");
    ok(&mut s, "COMMIT");
    ok(&mut s, "BEGIN");
    ok(&mut s, "CREATE TABLE z (x int)");
    ok(&mut s, "INSERT INTO c VALUES ('ddl-tx', clock_timestamp())");
    ok(&mut s, "COMMIT");
    ok(
        &mut s,
        "UPDATE c SET t = clock_timestamp() WHERE k = 'auto'",
    );
    let q = "SELECT string_agg(k || '=' || t, ' ' ORDER BY k) FROM c";
    let before = ok(&mut s, q);
    std::thread::sleep(std::time::Duration::from_millis(50));
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, q), before);
    child.kill().unwrap();
}
