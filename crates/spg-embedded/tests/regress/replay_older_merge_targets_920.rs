use spg_embedded::Database;
use spg_engine::json::{self, JsonValue};
use spg_storage::Value;
use std::cell::Cell;

use super::replay_older_release_log_920::with_910_replay;

const MERGE: &str = "MERGE INTO dst AS d USING t AS s ON d.id = s.id
    WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, s.g)";

fn assert_replayed_rows_and_index(db: &mut Database) {
    assert_eq!(
        db.query("SELECT id, n, g FROM t ORDER BY id").unwrap(),
        [
            vec![Value::Int(1), Value::Int(11), Value::Int(22)],
            vec![Value::Int(2), Value::Int(17), Value::Int(34)],
            vec![Value::Int(3), Value::Int(18), Value::Int(36)],
        ]
    );
    let lookup = "SELECT id FROM t WHERE g = 34";
    let plan = db.explain(lookup).unwrap().join("\n");
    assert!(plan.contains("t_g_idx"), "{plan}");
    assert_eq!(db.query(lookup).unwrap(), [vec![Value::Int(2)]]);
}

fn field<'a>(node: &'a JsonValue, key: &str) -> Option<&'a JsonValue> {
    let JsonValue::Object(fields) = node else {
        panic!("expected a plan object, got {node:?}");
    };
    fields.iter().find_map(|(k, v)| (k == key).then_some(v))
}

fn assert_json_targets(db: &mut Database) {
    let sql = format!("EXPLAIN (ANALYZE FALSE, COSTS OFF, FORMAT JSON) {MERGE}");
    let rows = db.query(&sql).unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected one JSON plan row, got {rows:?}");
    };
    let [Value::Text(doc)] = row.as_slice() else {
        panic!("expected one JSON plan column, got {row:?}");
    };
    let JsonValue::Array(items) = json::parse(doc).unwrap() else {
        panic!("expected a JSON plan array, got {doc}");
    };
    let [entry] = items.as_slice() else {
        panic!("expected one plan entry, got {items:?}");
    };
    let root = field(entry, "Plan").expect("plan root");
    let expected = json::parse(
        r#"[{"Relation Name":"dst_lo","Alias":"d_1"}, {"Relation Name":"dst_hi","Alias":"d_2"}]"#,
    )
    .unwrap();
    assert_eq!(field(root, "Target Tables"), Some(&expected), "{doc}");
}

fn assert_text_targets(db: &mut Database) {
    let sql = format!("EXPLAIN (ANALYZE FALSE, COSTS OFF) {MERGE}");
    let rows = db.query(&sql).unwrap();
    let lines: Vec<&str> = rows
        .iter()
        .map(|row| match row.as_slice() {
            [Value::Text(line)] => line.as_ref(),
            _ => panic!("expected one text column, got {row:?}"),
        })
        .collect();
    assert_eq!(
        lines,
        [
            "Merge on dst d",
            "  Merge on dst_lo d_1",
            "  Merge on dst_hi d_2",
            "  ->  Hash Left Join",
            "        Hash Cond: (s.id = d.id)",
            "        ->  Seq Scan on t s",
            "        ->  Hash",
            "              ->  Append",
            "                    ->  Seq Scan on dst_lo d_1",
            "                    ->  Seq Scan on dst_hi d_2",
        ]
    );
}

// v9.1.0 wrote the generated/DO fixture with SPG_WAL_ROW_REDO=0.
// Only the recovered source t comes from that WAL. The target is created
// inside a rolled-back transaction at both the WAL and checkpoint opens.
#[test]
fn replay_910_merge_hierarchy_plan_targets() {
    let opens = Cell::new(0);
    with_910_replay("embedded-910-wal-generated-do", |db| {
        opens.set(opens.get() + 1);
        assert_replayed_rows_and_index(db);
        for sql in [
            "BEGIN",
            "CREATE TABLE dst (id int, v int) PARTITION BY RANGE (id)",
            "CREATE TABLE dst_hi PARTITION OF dst FOR VALUES FROM (3) TO (10)",
            "CREATE TABLE dst_lo PARTITION OF dst FOR VALUES FROM (0) TO (3)",
        ] {
            db.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
        }
        assert_json_targets(db);
        assert_text_targets(db);
        assert_eq!(
            db.query("SELECT id, v FROM dst").unwrap(),
            Vec::<Vec<Value<'static>>>::new()
        );
        assert_replayed_rows_and_index(db);
        db.execute("ROLLBACK").unwrap();
    });
    assert_eq!(opens.get(), 2);
}
