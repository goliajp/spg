//! 9.2.0 — what depends on a dropped column or table goes with it, as in
//! PostgreSQL 18.6. A UNIQUE (a, b) losing b was kept as UNIQUE (a) and
//! refused rows PG takes; a foreign key on the dropped column made DROP
//! COLUMN demand CASCADE; a dropped table's triggers and rules stayed, so
//! a table made later under its name could not take a trigger of the same
//! name and silently ran the old rule.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn dependents_go_with_what_they_depend_on() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE cu (a int, b int, c int, UNIQUE (a, b))",
        "ALTER TABLE cu DROP COLUMN b",
        "INSERT INTO cu VALUES (1, 1), (1, 2)",
        "CREATE TABLE p (k int PRIMARY KEY)",
        "INSERT INTO p VALUES (1)",
        "CREATE TABLE c (x int, f int REFERENCES p, y int)",
        "ALTER TABLE c DROP COLUMN f",
        "INSERT INTO c VALUES (1, 99)",
        "CREATE TABLE rt (a int)",
        "CREATE TABLE rlog (a int)",
        "CREATE RULE r1 AS ON INSERT TO rt DO ALSO INSERT INTO rlog VALUES (NEW.a)",
        "INSERT INTO rt VALUES (7)",
        "DROP TABLE rt",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE TABLE tg (a int)",
        "CREATE TRIGGER t1 BEFORE INSERT ON tg FOR EACH ROW EXECUTE FUNCTION tf()",
        "DROP TABLE tg",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            rows(
                s,
                "SELECT count(*) FROM pg_constraint WHERE conrelid IN ('cu'::regclass, 'c'::regclass)"
            ),
            "0\n"
        );
        assert_eq!(
            rows(
                s,
                "SELECT (SELECT count(*) FROM pg_trigger WHERE tgname = 't1'), (SELECT count(*) FROM pg_rules WHERE rulename = 'r1')"
            ),
            "0|0\n"
        );
    };
    check(&mut s);
    for sql in [
        "CREATE TABLE tg (a int)",
        "CREATE TRIGGER t1 BEFORE INSERT ON tg FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TABLE rt (a int)",
        "INSERT INTO rt VALUES (8)",
        "DROP TABLE tg",
        "DROP TABLE rt",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT a FROM rlog"), "7\n");
    drop(s);
    let mut child = across_restarts(&dir, child, check);
    let _ = child.kill();
    let _ = child.wait();
}
