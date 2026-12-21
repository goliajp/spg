//! v7.17.0 Phase 3.5 → P0-42 — SQL:2003 / PG 15+ MERGE statement.
//!
//! Status: Phase 3.5 carved this out; v7.17.0 Phase 3.P0-42 lands
//! the real implementation. SPG accepts:
//!   * `MERGE INTO target [alias] USING source [alias] ON expr`
//!   * `WHEN MATCHED [AND expr] THEN { UPDATE SET … | DELETE | DO NOTHING }`
//!   * `WHEN NOT MATCHED [AND expr] THEN { INSERT (cols) VALUES (vals) | DO NOTHING }`
//!
//! v7.17 limitations (carved out as separate follow-ups):
//!   * Source must be a catalog table (no subquery source yet)
//!   * No RETURNING clause
//!   * No BY SOURCE / BY TARGET (PG 17+ extensions)
//!   * No row triggers / WAL bookkeeping inside the MERGE write path
//!   * No cardinality enforcement (PG-canonical: a target row
//!     covered twice raises an error; SPG silently applies the
//!     last firing action)
//!
//! INSERT … ON CONFLICT … DO UPDATE still works as the
//! upsert-shaped alternative.

use spg_engine::json::{self, JsonValue};
use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(r: QueryResult) -> Vec<Vec<Value<'static>>> {
    match r {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values).collect(),
        _ => panic!("expected rows"),
    }
}

fn setup(e: &mut Engine) {
    e.execute("CREATE TABLE target (id INT NOT NULL PRIMARY KEY, val INT NOT NULL)")
        .unwrap();
    e.execute("CREATE TABLE source (id INT NOT NULL, val INT NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO target VALUES (1, 100), (2, 200)")
        .unwrap();
    e.execute("INSERT INTO source VALUES (1, 150), (3, 300)")
        .unwrap();
}

fn explain_json(e: &mut Engine, sql: &str) -> JsonValue {
    let plan = rows(
        e.execute(&format!("EXPLAIN (COSTS OFF, FORMAT JSON) {sql}"))
            .unwrap(),
    );
    let [row] = plan.as_slice() else {
        panic!("expected one JSON plan row, got {plan:?}");
    };
    let [Value::Text(json)] = row.as_slice() else {
        panic!("expected one JSON plan column, got {row:?}");
    };
    json::parse(json).unwrap()
}

fn scan_aliases(plan: &JsonValue) -> Vec<(&str, &str)> {
    match plan {
        JsonValue::Array(items) => items.iter().flat_map(scan_aliases).collect(),
        JsonValue::Object(fields) => {
            let field = |name| {
                fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value)
            };
            if let (
                Some(JsonValue::String(kind)),
                Some(JsonValue::String(relation)),
                Some(JsonValue::String(alias)),
            ) = (field("Node Type"), field("Relation Name"), field("Alias"))
                && kind.ends_with("Scan")
            {
                return vec![(relation.as_str(), alias.as_str())];
            }
            fields
                .iter()
                .flat_map(|(_, value)| scan_aliases(value))
                .collect()
        }
        _ => Vec::new(),
    }
}

#[test]
fn merge_explain_json_reports_source_and_target_scan_aliases() {
    let mut e = Engine::new();
    setup(&mut e);
    let plan = explain_json(
        &mut e,
        "MERGE INTO target AS t USING source AS s ON t.id = s.id
         WHEN MATCHED THEN UPDATE SET val = s.val
         WHEN NOT MATCHED THEN INSERT (id, val) VALUES (s.id, s.val)",
    );
    assert_eq!(
        rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap()),
        [
            vec![Value::Int(1), Value::Int(100)],
            vec![Value::Int(2), Value::Int(200)]
        ]
    );
    let mut scans = scan_aliases(&plan);
    scans.sort_unstable();
    assert_eq!(scans, [("source", "s"), ("target", "t")]);
}

#[test]
fn select_explain_json_reports_relation_scan_alias() {
    let mut e = Engine::new();
    setup(&mut e);
    let plan = explain_json(&mut e, r#"SELECT * FROM source AS "source alias""#);
    assert_eq!(scan_aliases(&plan), [("source", "source alias")]);
    let plan = explain_json(&mut e, "SELECT * FROM source");
    assert_eq!(scan_aliases(&plan), [("source", "source")]);
}

#[test]
fn merge_upsert_updates_matched_and_inserts_not_matched() {
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "MERGE INTO target t USING source s ON t.id = s.id \
         WHEN MATCHED THEN UPDATE SET val = s.val \
         WHEN NOT MATCHED THEN INSERT (id, val) VALUES (s.id, s.val)",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap());
    assert_eq!(r.len(), 3);
    assert_eq!(r[0][1], Value::Int(150), "id=1 updated from 100 → 150");
    assert_eq!(r[1][1], Value::Int(200), "id=2 unchanged");
    assert_eq!(r[2][1], Value::Int(300), "id=3 inserted");
}

#[test]
fn merge_matched_delete_removes_matched_rows() {
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "MERGE INTO target t USING source s ON t.id = s.id \
         WHEN MATCHED THEN DELETE",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id FROM target ORDER BY id").unwrap());
    // id=1 deleted (matched); id=2 stays (no match in source).
    assert_eq!(r.len(), 1);
    assert_eq!(r[0][0], Value::Int(2));
}

#[test]
fn merge_with_when_matched_and_condition_filters() {
    // Use AND condition to update only when source val > 100.
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "MERGE INTO target t USING source s ON t.id = s.id \
         WHEN MATCHED AND s.val > 100 THEN UPDATE SET val = s.val",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap());
    assert_eq!(r.len(), 2);
    assert_eq!(r[0][1], Value::Int(150), "id=1 update fired (150 > 100)");
    assert_eq!(r[1][1], Value::Int(200), "id=2 unchanged (no source match)");
}

#[test]
fn merge_when_not_matched_only() {
    // Only the NOT MATCHED clause is provided — matched source
    // rows fall through without changes.
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "MERGE INTO target t USING source s ON t.id = s.id \
         WHEN NOT MATCHED THEN INSERT (id, val) VALUES (s.id, s.val)",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap());
    assert_eq!(r.len(), 3);
    assert_eq!(r[0][1], Value::Int(100), "id=1 NOT updated");
    assert_eq!(r[2][1], Value::Int(300), "id=3 inserted");
}

#[test]
fn merge_do_nothing_explicit() {
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "MERGE INTO target t USING source s ON t.id = s.id \
         WHEN MATCHED THEN DO NOTHING \
         WHEN NOT MATCHED THEN DO NOTHING",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap());
    assert_eq!(r.len(), 2);
    assert_eq!(r[0][1], Value::Int(100));
    assert_eq!(r[1][1], Value::Int(200));
}

#[test]
fn insert_on_conflict_do_update_workaround() {
    // PG's ON CONFLICT DO UPDATE covers the dominant MERGE
    // use case: upsert. Verified end-to-end here so the
    // customer-facing workaround doc has a known-good shape.
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "INSERT INTO target (id, val) VALUES (1, 150), (3, 300) \
         ON CONFLICT (id) DO UPDATE SET val = EXCLUDED.val",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap());
    assert_eq!(r.len(), 3);
    assert_eq!(r[0][1], Value::Int(150), "id=1 updated");
    assert_eq!(r[1][1], Value::Int(200), "id=2 unchanged");
    assert_eq!(r[2][1], Value::Int(300), "id=3 inserted");
}

#[test]
fn insert_on_conflict_do_nothing_alternative() {
    // The "INSERT-only-if-not-exists" MERGE shape maps to
    // ON CONFLICT DO NOTHING.
    let mut e = Engine::new();
    setup(&mut e);
    e.execute(
        "INSERT INTO target (id, val) VALUES (1, 999), (4, 400) \
         ON CONFLICT (id) DO NOTHING",
    )
    .unwrap();
    let r = rows(e.execute("SELECT id, val FROM target ORDER BY id").unwrap());
    assert_eq!(r.len(), 3, "id=4 inserted; id=1 preserved");
    assert_eq!(r[0][1], Value::Int(100), "id=1 NOT updated");
}

#[test]
fn merge_rejects_unreachable_when_clause() {
    // v7.38 (read01) — PG rejects a WHEN clause that follows an
    // unconditional WHEN of the same match kind ("unreachable WHEN clause
    // specified after unconditional WHEN clause"). Live-PG18.4-verified.
    let mut e = Engine::new();
    setup(&mut e);
    // Unconditional MATCHED then another MATCHED → unreachable.
    assert!(
        e.execute(
            "MERGE INTO target t USING source s ON t.id=s.id \
             WHEN MATCHED THEN DELETE \
             WHEN MATCHED THEN UPDATE SET val=s.val"
        )
        .is_err()
    );
    // Same for NOT MATCHED.
    assert!(
        e.execute(
            "MERGE INTO target t USING source s ON t.id=s.id \
             WHEN NOT MATCHED THEN DO NOTHING \
             WHEN NOT MATCHED THEN INSERT (id,val) VALUES(s.id,s.val)"
        )
        .is_err()
    );
    // Conditional-then-unconditional of the same kind is reachable → OK.
    e.execute(
        "MERGE INTO target t USING source s ON t.id=s.id \
         WHEN MATCHED AND s.val>140 THEN DELETE \
         WHEN MATCHED THEN UPDATE SET val=s.val",
    )
    .unwrap();
    // Unconditional MATCHED + unconditional NOT MATCHED (different kinds) → OK.
    let mut e2 = Engine::new();
    setup(&mut e2);
    e2.execute(
        "MERGE INTO target t USING source s ON t.id=s.id \
         WHEN MATCHED THEN DELETE \
         WHEN NOT MATCHED THEN INSERT (id,val) VALUES(s.id,s.val)",
    )
    .unwrap();
}

#[test]
fn merge_analyze_counts_inherited_target_candidates() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int, v int)",
        "CREATE TABLE child (extra text) INHERITS (dst)",
        "CREATE TABLE src (id int, v int)",
        "CREATE TABLE src_child () INHERITS (src)",
        "INSERT INTO dst VALUES (1,10)",
        "INSERT INTO child VALUES (2,20,'change'),(2,21,'keep'),(7,70,'delete')",
        "INSERT INTO src VALUES (1,11)",
        "INSERT INTO src_child VALUES (2,22),(3,33),(4,44)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let plan = rows(
        e.execute(
            "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF, FORMAT JSON)
         MERGE INTO dst d USING src s ON d.id=s.id
         WHEN MATCHED AND d.v=20 THEN UPDATE SET v=s.v
         WHEN NOT MATCHED AND s.id=3 THEN INSERT VALUES (s.id,s.v)
         WHEN NOT MATCHED BY SOURCE AND d.id=7 THEN DELETE
         RETURNING d.id",
        )
        .unwrap(),
    );
    let Value::Text(json) = &plan[0][0] else {
        panic!("expected JSON plan");
    };
    for field in [
        r#""Node Type": "Append""#,
        r#""Node Type": "Merge Source Scan""#,
        r#""Relation Name": "src_child""#,
        r#""Actual Rows": 3.00"#,
        r#""Actual Rows": 6.00"#,
        r#""Tuples Inserted": 1"#,
        r#""Tuples Updated": 1"#,
        r#""Tuples Deleted": 1"#,
        r#""Tuples Skipped": 3"#,
    ] {
        assert!(json.contains(field), "{field}: {json}");
    }
    let result = rows(e.execute("SELECT id, v FROM dst ORDER BY id, v").unwrap());
    assert_eq!(
        result,
        [(1, 10), (2, 21), (2, 22), (3, 33)].map(|(id, v)| vec![Value::Int(id), Value::Int(v)])
    );
}

#[test]
fn merge_analyze_shows_measured_insert_only_hierarchy_stage() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE leaf PARTITION OF dst FOR VALUES FROM (1) TO (10)",
        "CREATE TABLE src (id int, v int)",
        "INSERT INTO dst VALUES (2,20),(2,21)",
        "INSERT INTO src VALUES (2,22),(2,23),(3,33),(4,44)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let plan = rows(
        e.execute(
            "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF, FORMAT JSON)
             MERGE INTO dst d USING src s ON d.id=s.id
             WHEN NOT MATCHED BY TARGET AND s.id=3 THEN INSERT VALUES (s.id,s.v)",
        )
        .unwrap(),
    );
    let Value::Text(json) = &plan[0][0] else {
        panic!("expected JSON plan");
    };
    for field in [
        r#""Node Type": "Merge Stages""#,
        r#""Node Type": "Nested Loop""#,
        r#""Node Type": "Materialized Unmatched Source""#,
        r#""Join Filter": "(d.id = s.id)""#,
        r#""Actual Rows": 2.00"#,
        r#""Tuples Inserted": 1"#,
    ] {
        assert!(json.contains(field), "{field}: {json}");
    }
    assert!(!json.contains("Tuples Skipped"), "{json}");
    assert!(!json.contains("Hash Join"), "{json}");
    assert_eq!(
        rows(e.execute("SELECT id, v FROM dst ORDER BY id, v").unwrap()),
        [(2, 20), (2, 21), (3, 33)].map(|(id, v)| vec![Value::Int(id), Value::Int(v)])
    );
}
