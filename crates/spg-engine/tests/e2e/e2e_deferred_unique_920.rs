//! 9.2.0 — a deferred PK/UNIQUE constraint on UPDATE and MERGE. Each
//! answer is PostgreSQL 18's, measured.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn fresh() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE du (id int PRIMARY KEY, k int, \
         CONSTRAINT duk UNIQUE (k) DEFERRABLE INITIALLY DEFERRED)",
        "INSERT INTO du VALUES (1, 1), (2, 2)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

fn duplicates(e: &mut Engine) -> Value<'static> {
    match e
        .execute("SELECT count(*) - count(DISTINCT k) FROM du")
        .unwrap()
    {
        QueryResult::Rows { mut rows, .. } => rows.remove(0).values.remove(0),
        other => panic!("{other:?}"),
    }
}

/// Two rows swap their keys through a moment where both hold one — the
/// reason to declare the constraint DEFERRABLE. The UPDATE path checked it
/// at once, so the first UPDATE failed.
#[test]
fn an_update_leaves_a_deferred_unique_to_commit() {
    let mut e = fresh();
    for sql in [
        "BEGIN",
        "UPDATE du SET k = 1 WHERE id = 2",
        "UPDATE du SET k = 2 WHERE id = 1",
        "COMMIT",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    e.execute("BEGIN").unwrap();
    e.execute("UPDATE du SET k = 1 WHERE id = 1").unwrap();
    let refused = e.execute("COMMIT").unwrap_err();
    assert!(
        format!("{refused}").contains("\"duk\""),
        "names the declared constraint: {refused}"
    );
    assert_eq!(duplicates(&mut e), Value::BigInt(0));
}

/// A MERGE's duplicate is refused at COMMIT. It committed: COMMIT looked
/// only at the tables a write-set replays, which leave MERGE out.
#[test]
fn a_merge_duplicate_is_refused_at_commit() {
    for merge in [
        "MERGE INTO du USING (SELECT 3 AS id) s ON du.id = s.id \
         WHEN NOT MATCHED THEN INSERT VALUES (3, 1)",
        "MERGE INTO du USING (SELECT 2 AS id) s ON du.id = s.id \
         WHEN MATCHED THEN UPDATE SET k = 1",
    ] {
        let mut e = fresh();
        e.execute("BEGIN").unwrap();
        e.execute(merge)
            .unwrap_or_else(|err| panic!("{merge}: {err:?}"));
        assert!(e.execute("COMMIT").is_err(), "{merge}");
        assert_eq!(duplicates(&mut e), Value::BigInt(0), "{merge}");
    }
}
