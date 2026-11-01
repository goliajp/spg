//! 9.2.0 — a rule's ENABLE / DISABLE state survives a crash and a
//! checkpoint, and what a replica session's rules wrote replays the same.

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

const STATES: &str = "SELECT string_agg(rulename || ev_enabled::text, ',' ORDER BY rulename) FROM pg_rewrite \
                      WHERE ev_class = 't'::regclass";
const AUDIT: &str = "SELECT string_agg(msg, ',' ORDER BY msg) FROM audit";

#[test]
fn a_rules_state_and_what_it_wrote_survive_a_restart() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TABLE audit (msg text)",
        "CREATE RULE r_o AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('o')",
        "CREATE RULE r_r AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r')",
        "CREATE RULE r_d AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('d')",
        "ALTER TABLE t ENABLE REPLICA RULE r_r",
        "ALTER TABLE t DISABLE RULE r_d",
        "INSERT INTO t VALUES (1)",
        "SET session_replication_role = replica",
        "INSERT INTO t VALUES (2)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, STATES), "r_dD,r_oO,r_rR");
    assert_eq!(one(&mut s, AUDIT), "o,r");
    child.kill().unwrap();
    let _ = child.wait();

    for checkpoint in [true, false] {
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        assert_eq!(one(&mut s, STATES), "r_dD,r_oO,r_rR");
        assert_eq!(one(&mut s, AUDIT), "o,r");
        if checkpoint {
            ok(&mut s, "CHECKPOINT");
        }
        child.kill().unwrap();
        let _ = child.wait();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
