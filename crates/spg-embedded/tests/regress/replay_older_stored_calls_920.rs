//! 9.2.0 refuses a built-in call over constants that no form of the
//! function takes. A rule command, a write an older trigger body puts off
//! and a volatile default that 9.1.0 stored with such a call keep running
//! after the upgrade.

use spg_embedded::Database;
use spg_storage::Value;
use std::cell::Cell;

use super::replay_older_release_log_920::with_910_replay;

const WORDS: &str = "Seven dollars and zero cents";

fn count(db: &mut Database, sql: &str) -> i64 {
    match db.query(sql).unwrap()[0][0] {
        Value::BigInt(n) => n,
        ref other => panic!("{sql}: {other:?}"),
    }
}

/// `embedded-910-wal-stored-calls` was recorded by `v9.1.0` (8ce470bb2),
/// whose process ended without the Drop or a checkpoint, after
///
/// ```sql
/// CREATE TABLE t(a int);
/// CREATE TABLE log(w text);
/// CREATE RULE r AS ON INSERT TO t DO ALSO INSERT INTO log VALUES (cash_words(7));
/// INSERT INTO t VALUES (1);
/// CREATE TABLE bt(a int);
/// CREATE VIEW v AS SELECT a FROM bt;
/// CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
///   INSERT INTO log VALUES (cash_words(7)); RETURN NEW; END $$;
/// CREATE TRIGGER tr INSTEAD OF INSERT ON v FOR EACH ROW EXECUTE FUNCTION tf();
/// INSERT INTO v VALUES (1);
/// CREATE TABLE d(a int, b text DEFAULT cash_words(7) || random()::text);
/// INSERT INTO d(a) SELECT (random()*10)::int;
/// CREATE TABLE vt(a int, w text);
/// CREATE VIEW uv AS SELECT a, w FROM vt;
/// ALTER VIEW uv ALTER COLUMN w SET DEFAULT cash_words(7);
/// INSERT INTO uv(a) VALUES (1);
/// ```
///
/// 9.1.0 answered `log` with two rows of 'Seven dollars and zero cents',
/// one row of `d` whose `b` starts with it, and `uv` 1|NULL, live and
/// from a copy of its log.
#[test]
fn replay_910_wal_keeps_running_stored_calls() {
    let opens = Cell::new(0);
    with_910_replay("embedded-910-wal-stored-calls", |db| {
        opens.set(opens.get() + 1);
        let logged = format!("SELECT count(*) FROM log WHERE w = '{WORDS}'");
        let logged = logged.as_str();
        let drawn = format!("SELECT count(*) FROM d WHERE b LIKE '{WORDS}0%'");
        // each open finds what the ones before it wrote
        let (before, rows) = (2 * opens.get(), opens.get());
        assert_eq!(count(db, "SELECT count(*) FROM log"), before);
        assert_eq!((count(db, logged), count(db, &drawn)), (before, rows));
        // the rule's command
        db.execute("INSERT INTO t VALUES (2)").unwrap();
        assert_eq!(count(db, logged), before + 1);
        // the write the trigger body puts off
        db.execute("INSERT INTO v VALUES (2)").unwrap();
        assert_eq!(count(db, logged), before + 2);
        // the volatile default drawn into the source query
        db.execute("INSERT INTO d(a) SELECT (random()*10)::int")
            .unwrap();
        assert_eq!(count(db, &drawn), rows + 1);
        // 9.1.0 kept no default for the view's column
        db.execute("INSERT INTO uv(a) VALUES (10)").unwrap();
        let kept = "SELECT count(*) FROM vt WHERE w IS NULL";
        assert_eq!(count(db, kept), 2);
        db.execute("DELETE FROM vt WHERE a = 10").unwrap();
        // the same call, new
        let e = db
            .execute("INSERT INTO log VALUES (cash_words(7))")
            .unwrap_err();
        let e = format!("{e:?}");
        assert!(e.contains("cash_words(integer) does not exist"), "{e}");
    });
}
