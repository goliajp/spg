use spg_storage::Value;
use std::cell::Cell;

use super::replay_older_release_log_920::with_910_replay;

/// The WAL was written by v9.1.0 (8ce470bb294a2c923844bce665b64290d378cf8f)
/// with `SPG_WAL_ROW_REDO=0`. The writer exited after these statements
/// without taking a checkpoint. Both the writer and the old WAL-only reopen
/// returned (1, 1, 2) and (2, 1, 2) from receipt.
///
/// ```sql
/// CREATE TABLE queue (id int PRIMARY KEY);
/// INSERT INTO queue VALUES (1),(2),(3),(4);
/// CREATE TABLE receipt (id int PRIMARY KEY, chosen int NOT NULL,
///     doubled int GENERATED ALWAYS AS (chosen * 2) STORED);
/// CREATE INDEX receipt_doubled ON receipt(doubled);
/// CREATE FUNCTION take_volatile() RETURNS integer LANGUAGE plpgsql VOLATILE SECURITY INVOKER AS $$
/// DECLARE chosen integer;
/// BEGIN
///     SELECT id INTO chosen FROM queue ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED;
///     RETURN chosen;
/// END $$;
/// CREATE FUNCTION take_stable() RETURNS integer LANGUAGE plpgsql STABLE SECURITY INVOKER AS $$
/// DECLARE chosen integer;
/// BEGIN
///     SELECT id INTO chosen FROM queue ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED;
///     RETURN chosen;
/// END $$;
/// INSERT INTO receipt (id, chosen) SELECT 1, take_volatile();
/// INSERT INTO receipt (id, chosen) SELECT 2, take_stable();
/// ```
#[test]
fn replay_910_wal_preserves_committed_invoker_results() {
    let opens = Cell::new(0);
    with_910_replay("embedded-910-wal-invoker", |db| {
        opens.set(opens.get() + 1);
        assert_eq!(
            db.query("SELECT id, chosen, doubled FROM receipt ORDER BY id")
                .unwrap(),
            [
                vec![Value::Int(1), Value::Int(1), Value::Int(2)],
                vec![Value::Int(2), Value::Int(1), Value::Int(2)],
            ]
        );
        let lookup = "SELECT id FROM receipt WHERE doubled = 2";
        let plan = db.explain(lookup).unwrap().join("\n");
        assert!(plan.contains("receipt_doubled"), "{plan}");
        let keys = db.query(lookup).unwrap();
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(keys.contains(&vec![Value::Int(1)]), "{keys:?}");
        assert!(keys.contains(&vec![Value::Int(2)]), "{keys:?}");
        assert_eq!(
            db.query(
                "SELECT proname, provolatile FROM pg_proc WHERE proname IN \
                 ('take_stable', 'take_volatile') ORDER BY proname",
            )
            .unwrap(),
            [
                vec![Value::text("take_stable"), Value::Char1(b's')],
                vec![Value::text("take_volatile"), Value::Char1(b'v')],
            ]
        );
    });
    assert_eq!(opens.get(), 2);
}
