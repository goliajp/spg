//! 9.1.1 — updating the same row over and over does not grow its index
//! entry without bound.
//!
//! Under in-place MVCC an UPDATE appends a new row version, and every
//! index takes an entry for it. The versioned insert already knew how to
//! drop a key's dead entries while it holds that key's posting list
//! (round 493, amortised in 558) — but only INSERT ever published the
//! floor it prunes under. UPDATE and MERGE left it at 0, so a row
//! updated repeatedly grew one entry per version under the same key
//! until autovacuum rebuilt the index, and every lookup walked them all.
//! Measured on `UPDATE issues SET event_count = event_count + 1 WHERE
//! id = $1` with autovacuum off: 4,868 tps in the first five seconds,
//! 1,223 by the eighth, with 82,347 dead versions behind the key.
//!
//! Asserted on the ENTRY COUNT, not on a timing.

use spg_engine::Engine;
use spg_storage::{IndexKey, IndexKind, Value};

fn entries_under(e: &Engine, table: &str, index_col: usize, key: &Value<'static>) -> usize {
    let t = e.catalog().get(table).expect("table");
    let idx = t
        .indices()
        .iter()
        .find(|i| i.column_position == index_col && matches!(i.kind, IndexKind::BTree(_)))
        .expect("a btree on the column");
    let IndexKind::BTree(map) = &idx.kind else {
        unreachable!()
    };
    map.get(&IndexKey::from_value(key).expect("keyable"))
        .map_or(0, |p| p.len())
}

#[test]
fn an_updated_row_keeps_a_bounded_index_entry() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE h (id int PRIMARY KEY, n int NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO h VALUES (1, 0), (2, 0)").unwrap();

    // 300, deliberately: the engine vacuums inline once a table holds
    // 1,000 dead versions, and a vacuum rebuilds the index — so at 1,000
    // updates this pin read "bounded" with the fix REMOVED, because the
    // vacuum had just run. Below the threshold the only thing that can
    // keep the entry small is the pruning under test.
    for _ in 0..300 {
        e.execute("UPDATE h SET n = n + 1 WHERE id = 1").unwrap();
    }
    // The answer is right…
    let n = match e.execute("SELECT n FROM h WHERE id = 1").unwrap() {
        spg_engine::QueryResult::Rows { rows, .. } => rows[0].values[0].clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(n, Value::Int(300));
    // …no vacuum has run — the witness that whatever keeps the entry
    // small below is not a vacuum: the dead versions are all still here…
    let physical = e.catalog().get("h").unwrap().rows().len();
    assert!(
        physical > 100,
        "{physical} physical rows: a vacuum ran, and this pin would prove nothing"
    );
    // …and the key did not collect them. Pruning is amortised (it runs
    // when the list has doubled), so the bound is a small constant.
    let under = entries_under(&e, "h", 0, &Value::Int(1));
    assert!(
        under <= 4,
        "id = 1 carries {under} index entries after 300 updates; it must stay bounded"
    );
}

#[test]
fn merge_also_keeps_the_entry_bounded() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE h (id int PRIMARY KEY, n int NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO h VALUES (1, 0)").unwrap();
    for _ in 0..300 {
        e.execute(
            "MERGE INTO h USING (SELECT 1 AS id) s ON h.id = s.id \
             WHEN MATCHED THEN UPDATE SET n = h.n + 1",
        )
        .unwrap();
    }
    let physical = e.catalog().get("h").unwrap().rows().len();
    assert!(physical > 100, "{physical} physical rows: a vacuum ran");
    let under = entries_under(&e, "h", 0, &Value::Int(1));
    assert!(
        under <= 4,
        "id = 1 carries {under} index entries after 300 MERGEs; it must stay bounded"
    );
}
