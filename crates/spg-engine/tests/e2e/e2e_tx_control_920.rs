//! 9.2.0 — a savepoint of a name already taken stands before the older
//! one, which is there again once it is released; `AND CHAIN`; a block a
//! statement that does not parse failed. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_released_savepoint_uncovers_the_older_one() {
    for first in ["SELECT 1", "CREATE TABLE other (x int)"] {
        let mut e = Engine::new();
        for sql in [
            "CREATE TABLE tt (a int)",
            "BEGIN",
            first,
            "SAVEPOINT s",
            "SET work_mem = '1MB'",
            "INSERT INTO tt VALUES (1)",
            "SAVEPOINT s",
            "SET work_mem = '2MB'",
            "INSERT INTO tt VALUES (2)",
            "RELEASE s",
        ] {
            e.execute(sql).unwrap();
        }
        assert_eq!(run(&mut e, "SELECT count(*) FROM tt"), "2");
        e.execute("ROLLBACK TO s").unwrap();
        assert_eq!(run(&mut e, "SELECT count(*) FROM tt"), "0", "{first}");
        assert_ne!(run(&mut e, "SHOW work_mem"), "1MB");
        e.execute("RELEASE s").unwrap();
        let gone = e.execute("ROLLBACK TO s").unwrap_err();
        assert_eq!(gone.to_string(), "savepoint \"s\" does not exist");
    }
}

#[test]
fn the_engine_chains_and_fails_a_block() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE tt (a int)").unwrap();
    for sql in [
        "BEGIN ISOLATION LEVEL REPEATABLE READ",
        "INSERT INTO tt VALUES (1)",
        "COMMIT AND CHAIN",
        "INSERT INTO tt VALUES (2)",
        "ROLLBACK AND CHAIN",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(run(&mut e, "SHOW transaction_isolation"), "repeatable read");
    e.execute("INSERT INTO tt VALUES (3)").unwrap();
    e.execute("selct").unwrap_err();
    e.execute("COMMIT").unwrap();
    assert_eq!(run(&mut e, "SELECT count(*) FROM tt"), "1");
}
