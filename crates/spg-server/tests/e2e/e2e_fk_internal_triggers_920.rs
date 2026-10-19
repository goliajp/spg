//! 9.2.0 — a foreign key switched off with `DISABLE TRIGGER ALL` stays off
//! across a crash and a checkpoint, the rows written meanwhile stay, and
//! every trigger, internal or not, keeps its oid and name.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

const TRIGGERS: &str = "SELECT string_agg(oid::text || tgname || tgenabled::text, ',' ORDER BY oid) \
                        FROM pg_trigger";

#[test]
fn a_disabled_key_and_its_triggers_survive_a_restart() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (pid int REFERENCES p(id))",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE TRIGGER t1 AFTER INSERT ON c FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER t2 AFTER INSERT ON c FOR EACH ROW EXECUTE FUNCTION tf()",
        "DROP TRIGGER t1 ON c",
        "ALTER TABLE c DISABLE TRIGGER ALL",
        "INSERT INTO c VALUES (99)",
    ] {
        ok(&mut s, sql);
    }
    let before = one(&mut s, TRIGGERS);
    assert_eq!(
        before.matches("RI_ConstraintTrigger_").count(),
        4,
        "{before}"
    );
    assert_eq!(before.matches('D').count(), 3, "{before}");
    child.kill().unwrap();
    let _ = child.wait();

    for checkpoint in [true, false] {
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        assert_eq!(one(&mut s, TRIGGERS), before);
        assert_eq!(
            one(&mut s, "SELECT string_agg(pid::text, ',') FROM c"),
            "99"
        );
        if checkpoint {
            ok(&mut s, "CHECKPOINT");
        }
        child.kill().unwrap();
        let _ = child.wait();
    }

    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, "INSERT INTO c VALUES (98)");
    ok(&mut s, "ALTER TABLE c ENABLE TRIGGER ALL");
    assert!(q(&mut s, "INSERT INTO c VALUES (97)").is_err());
    child.kill().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
