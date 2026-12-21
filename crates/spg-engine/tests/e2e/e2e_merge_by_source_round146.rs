//! v7.39 (read01 round 146, PG17 parse_merge.c) — `WHEN NOT MATCHED BY
//! SOURCE` (target rows no source row matches; UPDATE / DELETE / DO NOTHING
//! only) and its `BY TARGET` synonym. Locked byte-identical against PG 18.4:
//! INSERT under BY SOURCE is a syntax error, a source-column reference in a
//! BY SOURCE clause is PG's "invalid reference" error, and the three-branch
//! MATCHED / BY SOURCE / BY TARGET combo produces PG's exact result.
//!
//! Also pins the storage-position fix this round surfaced: MERGE used the
//! VISIBLE-SNAPSHOT ordinal as a storage position when applying updates /
//! deletes, so once dead row versions preceded a target row (any prior MVCC
//! update or delete on the table) MERGE mutated the WRONG rows.

use spg_engine::json::{self, JsonValue};
use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn pairs(e: &mut Engine, sql: &str) -> Vec<(i32, i32)> {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| match (&r.values[0], &r.values[1]) {
                (spg_storage::Value::Int(a), spg_storage::Value::Int(b)) => (*a, *b),
                other => panic!("{other:?}"),
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn affected(e: &mut Engine, sql: &str) -> usize {
    match e.execute(sql).unwrap() {
        QueryResult::CommandOk { affected, .. } => affected,
        other => panic!("{other:?}"),
    }
}

fn setup(e: &mut Engine) {
    e.execute("CREATE TABLE mt(id int, v int)").unwrap();
    e.execute("CREATE TABLE ms(id int, v int)").unwrap();
    e.execute("INSERT INTO mt VALUES (1,10),(2,20),(4,40)")
        .unwrap();
    e.execute("INSERT INTO ms VALUES (1,100),(3,300)").unwrap();
}

#[test]
fn by_source_conditional_update() {
    let mut e = Engine::new();
    setup(&mut e);
    // Unmatched-by-source rows are {2,4}; the AND keeps only v > 25 → row 4.
    assert_eq!(
        affected(
            &mut e,
            "MERGE INTO mt USING ms ON mt.id = ms.id WHEN NOT MATCHED BY SOURCE AND mt.v > 25 THEN UPDATE SET v = -1"
        ),
        1
    );
    assert_eq!(
        pairs(&mut e, "SELECT id, v FROM mt ORDER BY id"),
        vec![(1, 10), (2, 20), (4, -1)]
    );
}

#[test]
fn three_branch_combo_matches_pg() {
    let mut e = Engine::new();
    setup(&mut e);
    // MATCHED updates id=1; BY SOURCE deletes {2,4}; BY TARGET inserts id=3.
    assert_eq!(
        affected(
            &mut e,
            "MERGE INTO mt USING ms ON mt.id = ms.id WHEN MATCHED THEN UPDATE SET v = ms.v WHEN NOT MATCHED BY SOURCE THEN DELETE WHEN NOT MATCHED BY TARGET THEN INSERT VALUES (ms.id, ms.v)"
        ),
        4
    );
    assert_eq!(
        pairs(&mut e, "SELECT id, v FROM mt ORDER BY id"),
        vec![(1, 100), (3, 300)]
    );
    // A second BY SOURCE pass finds nothing (every target row now matches).
    assert_eq!(
        affected(
            &mut e,
            "MERGE INTO mt USING ms ON mt.id = ms.id WHEN NOT MATCHED BY SOURCE THEN DELETE"
        ),
        0
    );
}

#[test]
fn insert_under_by_source_is_syntax_error() {
    let mut e = Engine::new();
    setup(&mut e);
    let m = match e.execute(
        "MERGE INTO mt USING ms ON mt.id = ms.id WHEN NOT MATCHED BY SOURCE THEN INSERT VALUES (0,0)",
    ) {
        Err(x) => format!("{x}"),
        Ok(_) => panic!("expected error"),
    };
    assert!(m.contains("syntax error at or near \"INSERT\""), "{m}");
}

#[test]
fn source_column_ref_in_by_source_rejected() {
    let mut e = Engine::new();
    setup(&mut e);
    let m = match e.execute(
        "MERGE INTO mt USING ms ON mt.id = ms.id WHEN NOT MATCHED BY SOURCE THEN UPDATE SET v = ms.v",
    ) {
        Err(x) => format!("{x}"),
        Ok(_) => panic!("expected error"),
    };
    assert!(
        m.contains("invalid reference to FROM-clause entry for table \"ms\""),
        "{m}"
    );
}

#[test]
fn positions_survive_prior_mvcc_versions() {
    // Under default MVCC, an UPDATE tombstones the old version and appends
    // the new one — snapshot ordinals then diverge from storage positions.
    // MERGE previously deleted/updated by ordinal, hitting the wrong rows.
    let mut e = Engine::new();
    setup(&mut e);
    // Create a dead version ahead of rows 2 and 4.
    e.execute("UPDATE mt SET v = 11 WHERE id = 1").unwrap();
    // Now delete the unmatched-by-source rows {2,4}.
    assert_eq!(
        affected(
            &mut e,
            "MERGE INTO mt USING ms ON mt.id = ms.id WHEN NOT MATCHED BY SOURCE THEN DELETE"
        ),
        2
    );
    assert_eq!(
        pairs(&mut e, "SELECT id, v FROM mt ORDER BY id"),
        vec![(1, 11)]
    );
    // And a MATCHED update after further churn lands on the right row.
    e.execute("INSERT INTO mt VALUES (5,50)").unwrap();
    e.execute("UPDATE mt SET v = 12 WHERE id = 1").unwrap();
    assert_eq!(
        affected(
            &mut e,
            "MERGE INTO mt USING ms ON mt.id = ms.id WHEN MATCHED THEN UPDATE SET v = ms.v"
        ),
        1
    );
    assert_eq!(
        pairs(&mut e, "SELECT id, v FROM mt ORDER BY id"),
        vec![(1, 100), (5, 50)]
    );
}

#[test]
fn by_source_returning() {
    let mut e = Engine::new();
    setup(&mut e);
    match e
        .execute("MERGE INTO mt USING ms ON mt.id = ms.id WHEN NOT MATCHED BY SOURCE AND mt.v > 25 THEN DELETE RETURNING merge_action(), mt.id")
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => {
            assert_eq!(rows.len(), 1);
            match (&rows[0].values[0], &rows[0].values[1]) {
                (spg_storage::Value::Text(a), spg_storage::Value::Int(id)) => {
                    assert_eq!(a.as_ref(), "DELETE");
                    assert_eq!(*id, 4);
                }
                other => panic!("{other:?}"),
            }
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn explain_empty_union_by_source_delete_leaves_partition_rows_intact() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE src (id int, payload int)",
        "INSERT INTO src VALUES (2,20), (4,40)",
        "CREATE TABLE dst (id int, payload int) PARTITION BY RANGE (id)",
        "CREATE TABLE dst_leaf PARTITION OF dst FOR VALUES FROM (0) TO (10)",
        "INSERT INTO dst VALUES (2,200), (6,600)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }

    let source = "(SELECT id, payload FROM src WHERE 13 = 14
                   UNION ALL
                   SELECT id, payload FROM src WHERE 21 > 22) AS s";
    let merge = format!(
        "MERGE INTO dst AS d USING {source} ON d.id = s.id
         WHEN MATCHED THEN UPDATE SET payload = s.payload + 1
         WHEN NOT MATCHED BY SOURCE THEN DELETE"
    );
    let using_rows = format!("SELECT s.id, s.payload FROM {source} ORDER BY 1, 2");
    // every target row qualifies for deletion when the source is empty
    for format in ["TEXT", "JSON"] {
        assert_empty_union_merge_rows(&mut e, &using_rows, &format!("before {format}"));
        let sql = format!("EXPLAIN (COSTS OFF, FORMAT {format}) {merge}");
        let QueryResult::Rows { rows, .. } =
            e.execute(&sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
        else {
            panic!("expected {format} EXPLAIN rows");
        };
        let Some(row) = rows.first() else {
            panic!("expected a {format} plan");
        };
        let [Value::Text(plan)] = row.values.as_slice() else {
            panic!("expected one {format} plan column, got {:?}", row.values);
        };
        if format == "TEXT" {
            assert_eq!(
                plan.split_whitespace().take(3).collect::<Vec<_>>(),
                ["Merge", "on", "dst"],
                "{plan}"
            );
        } else {
            assert_eq!(rows.len(), 1);
            assert_merge_json_root(plan);
        }
        assert_empty_union_merge_rows(&mut e, &using_rows, &format!("after {format}"));
    }
}

fn assert_empty_union_merge_rows(e: &mut Engine, using_rows: &str, phase: &str) {
    for (relation, expected) in [
        ("dst", [(2, 200), (6, 600)]),
        ("dst_leaf", [(2, 200), (6, 600)]),
        ("src", [(2, 20), (4, 40)]),
    ] {
        let sql = format!("SELECT id, payload FROM {relation} ORDER BY 1, 2");
        assert_eq!(pairs(e, &sql), expected, "{relation} {phase}");
    }
    assert!(pairs(e, using_rows).is_empty(), "USING rows {phase}");
}

fn assert_merge_json_root(plan: &str) {
    let JsonValue::Array(entries) = json::parse(plan).unwrap() else {
        panic!("expected a JSON plan array, got {plan}");
    };
    let [JsonValue::Object(entry)] = entries.as_slice() else {
        panic!("expected a single JSON plan entry, got {plan}");
    };
    let Some((_, JsonValue::Object(root))) = entry.iter().find(|(key, _)| key == "Plan") else {
        panic!("missing JSON plan root in {plan}");
    };
    for (key, expected) in [
        ("Node Type", "ModifyTable"),
        ("Operation", "Merge"),
        ("Relation Name", "dst"),
    ] {
        let value = root
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value);
        assert_eq!(value, Some(&JsonValue::String(expected.into())), "{plan}");
    }
}
