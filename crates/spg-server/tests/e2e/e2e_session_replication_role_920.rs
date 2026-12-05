//! 9.2.0 — what a `replica` session wrote comes back after a crash as it
//! was written: its unchecked foreign keys and its unfired triggers stay
//! so on replay, while another session's ordinary writes beside it fire
//! as they did. A trigger's REPLICA / ALWAYS state survives a restart
//! from the WAL and from the catalog file.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn check(s: &mut TcpStream) {
    assert_eq!(
        one(s, "SELECT string_agg(pid::text, ',' ORDER BY pid) FROM c"),
        "7,99"
    );
    // a keyed table's rows are logged by key, a keyless one's as inserts
    assert_eq!(
        one(s, "SELECT string_agg(id || ':' || pid, ',') FROM ck"),
        "5:98"
    );
    assert_eq!(
        one(s, "SELECT string_agg(msg, ',' ORDER BY msg) FROM audit"),
        "t_a,t_a,t_o,t_r"
    );
    assert_eq!(
        one(
            s,
            "SELECT string_agg(tgname || tgenabled::text, ',' ORDER BY tgname) FROM pg_trigger \
             WHERE NOT tgisinternal"
        ),
        "t_aA,t_oO,t_rR"
    );
}

#[test]
fn a_replica_sessions_writes_replay_as_they_ran() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (pid int REFERENCES p(id))",
        "CREATE TABLE ck (id int PRIMARY KEY, pid int REFERENCES p(id))",
        "CREATE TABLE audit (msg text)",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO audit VALUES (TG_NAME); RETURN NEW; END $$",
        "CREATE TRIGGER t_o AFTER INSERT ON p FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER t_r AFTER INSERT ON p FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER t_a AFTER INSERT ON p FOR EACH ROW EXECUTE FUNCTION tf()",
        "ALTER TABLE p ENABLE REPLICA TRIGGER t_r",
        "ALTER TABLE p ENABLE ALWAYS TRIGGER t_a",
    ] {
        ok(&mut a, sql);
    }
    ok(&mut a, "SET session_replication_role = replica");
    ok(&mut a, "INSERT INTO c VALUES (99)");
    ok(&mut a, "INSERT INTO ck VALUES (5, 98)");
    ok(&mut a, "INSERT INTO p VALUES (1)");
    ok(&mut b, "INSERT INTO p VALUES (7)");
    ok(&mut b, "INSERT INTO c VALUES (7)");
    assert!(q(&mut b, "INSERT INTO c VALUES (98)").is_err());
    // a: t_r and t_a fired for row 1; b: t_o and t_a for row 7
    assert_eq!(one(&mut a, "SELECT count(*) FROM audit"), "4");
    check(&mut a);
    child.kill().unwrap();
    let _ = child.wait();

    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    check(&mut s);
    ok(&mut s, "CHECKPOINT");
    child.kill().unwrap();
    let _ = child.wait();

    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    check(&mut s);
    child.kill().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
