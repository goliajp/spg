//! v6.7.3 — cold-segment compaction.
//!
//! Engine-level e2e gates for `COMPACT COLD SEGMENTS`. The
//! server-level manifest-atomicity gate
//! (`manifest_swap_is_atomic_under_crash`) lives separately under
//! `crates/spg-server/tests/e2e_compaction_chaos.rs` — it needs
//! the `spg-server` binary + a `db_path` round-trip to exercise
//! the persist+reload path.

use spg_engine::{COMPACTION_TARGET_DEFAULT_BYTES, Engine, QueryResult};
use spg_storage::segment::{SEGMENT_MAGIC_V4, SEGMENT_MAGIC_V5};
use spg_storage::{
    IndexKey, Row, RowLocator, SEGMENT_PAGE_BYTES, Value, encode_row_body_dense, encode_segment,
};

fn populated_users(eng: &mut Engine, n: i64) {
    eng.execute("CREATE TABLE users (id INT NOT NULL, name TEXT)")
        .unwrap();
    eng.execute("CREATE INDEX by_id ON users (id)").unwrap();
    for id in 0..n {
        eng.execute(&format!("INSERT INTO users VALUES ({id}, 'u-{id}')"))
            .unwrap();
    }
}

fn read_rows(res: QueryResult) -> Vec<Vec<Value<'static>>> {
    match res {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values.clone()).collect(),
        other => panic!("expected Rows, got {other:?}"),
    }
}

/// v6.7.3 L2 ship-gate #1.
/// Two small cold segments produced by back-to-back freezes are
/// merged into a single larger one by `COMPACT COLD SEGMENTS`.
/// Active cold-segment count drops back to 1; every previously
/// frozen PK still resolves through the merged segment.
#[test]
fn compact_merges_small_segments() {
    let mut eng = Engine::new();
    populated_users(&mut eng, 8);
    eng.freeze_oldest_to_cold("users", "by_id", 3).unwrap();
    eng.freeze_oldest_to_cold("users", "by_id", 3).unwrap();
    assert_eq!(eng.catalog().cold_segment_count(), 2);

    let res = eng.execute("COMPACT COLD SEGMENTS").unwrap();
    let rows = read_rows(res);
    assert_eq!(rows.len(), 1, "exactly one (table, index) pair compacted");
    let report = &rows[0];
    assert_eq!(report[0], Value::text("users"));
    assert_eq!(report[1], Value::text("by_id"));
    // sources_merged = 2; merged_rows = 6; deleted_rows_pruned = 0.
    assert_eq!(report[2], Value::BigInt(2));
    assert_eq!(report[4], Value::BigInt(6));
    assert_eq!(report[5], Value::BigInt(0));

    assert_eq!(eng.catalog().cold_segment_count(), 1);
    // Every PK still resolves: the 6 frozen via merged segment, the
    // 2 hot rows in-place.
    for id in 0..8i64 {
        let row = eng
            .catalog()
            .lookup_by_pk("users", "by_id", &IndexKey::Int(id))
            .unwrap_or_else(|| panic!("PK {id} lost after compaction"));
        match &row.values[0] {
            Value::Int(n) => assert_eq!(*n, id as i32),
            other => panic!("PK column not Int: {other:?}"),
        }
    }
}

/// v6.7.3 L2 ship-gate #2.
/// `DELETE`-touched cold rows leave behind shadowed BTree
/// locators; the merge GC's the corresponding payloads. Verify
/// `deleted_rows_pruned` reports the count + the shadowed PKs
/// stay invisible after compaction.
#[test]
fn compaction_drops_deleted_rows() {
    let mut eng = Engine::new();
    populated_users(&mut eng, 6);
    eng.freeze_oldest_to_cold("users", "by_id", 3).unwrap();
    eng.freeze_oldest_to_cold("users", "by_id", 3).unwrap();
    // DELETE crosses through the v5.2.3 shadow_cold_row path for
    // frozen rows. Use the SQL surface so the engine wires the
    // shadow correctly.
    eng.execute("DELETE FROM users WHERE id = 1").unwrap();
    eng.execute("DELETE FROM users WHERE id = 4").unwrap();

    let res = eng.execute("COMPACT COLD SEGMENTS").unwrap();
    let rows = read_rows(res);
    assert_eq!(rows.len(), 1);
    let report = &rows[0];
    assert_eq!(report[2], Value::BigInt(2), "2 sources merged");
    assert_eq!(
        report[4],
        Value::BigInt(4),
        "6 frozen − 2 shadowed = 4 live"
    );
    assert_eq!(report[5], Value::BigInt(2), "2 deleted rows pruned");

    // The deleted PKs do NOT come back through the merged segment.
    for gone in [1i64, 4] {
        let row = eng
            .execute(&format!("SELECT id FROM users WHERE id = {gone}"))
            .unwrap();
        let rows = read_rows(row);
        assert!(
            rows.is_empty(),
            "deleted PK {gone} reappeared after compaction"
        );
    }
    // The non-deleted frozen PKs still resolve.
    for live in [0i64, 2, 3, 5] {
        let row = eng
            .execute(&format!("SELECT id FROM users WHERE id = {live}"))
            .unwrap();
        let rows = read_rows(row);
        assert_eq!(rows.len(), 1, "live PK {live} disappeared");
    }
}

/// Sanity: with only one freeze (one small cold segment) the SQL
/// is a no-op and returns an empty result set.
#[test]
fn compact_is_noop_with_one_segment() {
    let mut eng = Engine::new();
    populated_users(&mut eng, 4);
    eng.freeze_oldest_to_cold("users", "by_id", 2).unwrap();
    let res = eng.execute("COMPACT COLD SEGMENTS").unwrap();
    let rows = read_rows(res);
    assert!(rows.is_empty(), "no merge happened, empty report");
    assert_eq!(eng.catalog().cold_segment_count(), 1);
}

/// Round-trip the catalog snapshot after compaction + reload the
/// merged segment at its baked-in id (mirrors what spg-server's
/// manifest-driven boot does on restart). Every cold row stays
/// resolvable byte-identically across the bounce.
#[test]
fn compact_then_serialize_then_reload_via_load_at() {
    let mut eng = Engine::new();
    populated_users(&mut eng, 6);
    eng.freeze_oldest_to_cold("users", "by_id", 3).unwrap();
    eng.freeze_oldest_to_cold("users", "by_id", 3).unwrap();
    let res = eng
        .compact_cold_segments_with_target(COMPACTION_TARGET_DEFAULT_BYTES)
        .unwrap();
    assert_eq!(res.len(), 1);
    let (_, _, report) = &res[0];
    let merged_id = report.merged_segment_id.unwrap();
    let merged_bytes = report.merged_segment_bytes.clone();

    let snap = eng.catalog().serialize();
    let mut restored_cat = spg_storage::Catalog::deserialize(&snap).expect("deserialize");
    restored_cat
        .load_segment_bytes_at(merged_id, merged_bytes)
        .expect("reload merged");
    for id in 0..6i64 {
        let row = restored_cat
            .lookup_by_pk("users", "by_id", &IndexKey::Int(id))
            .unwrap_or_else(|| panic!("PK {id} lost across roundtrip"));
        match &row.values[0] {
            Value::Int(n) => assert_eq!(*n, id as i32),
            other => panic!("PK column not Int: {other:?}"),
        }
    }
    assert_eq!(restored_cat.cold_segment_count(), 1);
}

/// Rows `(n, n * 10, 'r<n>')` of table `t` in a segment under `magic`,
/// referenced by the index on column `at`.
fn attach(eng: &mut Engine, magic: [u8; 8], index: &str, at: usize, ns: [i32; 2]) -> u32 {
    let mut catalog = eng.catalog().clone();
    let schema = catalog.get("t").unwrap().schema().clone();
    let rows = ns.map(|n| {
        [
            Value::Int(n),
            Value::Int(n * 10),
            Value::text(format!("r{n}")),
        ]
    });
    let key = |r: &[Value<'static>; 3]| match r[at] {
        Value::Int(n) => i64::from(n),
        ref other => panic!("{other:?}"),
    };
    let bodies = rows.each_ref().map(|r| {
        let body = encode_row_body_dense(&Row::new(r.to_vec()), &schema);
        (key(r).cast_unsigned(), body)
    });
    let (mut bytes, _) = encode_segment(bodies.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    // the footer's checksum leaves the magic out
    bytes[..8].copy_from_slice(&magic);
    let segment_id = catalog.load_segment_bytes(bytes).unwrap();
    let keys = rows
        .iter()
        .map(|r| (IndexKey::Int(key(r)), cold(segment_id)));
    let t = catalog.get_mut("t").unwrap();
    t.register_cold_locators(index, keys.collect::<Vec<_>>())
        .unwrap();
    eng.replace_catalog(catalog);
    segment_id
}

fn cold(segment_id: u32) -> RowLocator {
    RowLocator::Cold {
        segment_id,
        page_offset: 0,
    }
}

fn two_index_table() -> Engine {
    let mut eng = Engine::new();
    for sql in [
        "CREATE TABLE t (id int NOT NULL, n int NOT NULL, note text)",
        "CREATE INDEX by_id ON t (id)",
        "CREATE INDEX by_n ON t (n)",
    ] {
        eng.execute(sql).unwrap();
    }
    eng
}

fn assert_found(eng: &Engine, index: &str, keys: impl IntoIterator<Item = i64>) {
    for key in keys {
        let row = eng
            .catalog()
            .lookup_by_pk("t", index, &IndexKey::Int(key))
            .unwrap_or_else(|| panic!("{index} {key}"));
        let id = if index == "by_n" { key / 10 } else { key };
        assert_eq!(row.values[2], Value::text(format!("r{id}")));
    }
}

/// An index with two small segments of each of two layouts answers a row per
/// layout, the older first.
#[test]
fn the_statement_merges_each_layout_of_an_index() {
    let mut eng = two_index_table();
    for (ns, magic) in [
        ([1, 2], SEGMENT_MAGIC_V5),
        ([3, 4], SEGMENT_MAGIC_V4),
        ([5, 6], SEGMENT_MAGIC_V5),
        ([7, 8], SEGMENT_MAGIC_V4),
    ] {
        attach(&mut eng, magic, "by_id", 0, ns);
    }
    let rows = read_rows(eng.execute("COMPACT COLD SEGMENTS").unwrap());
    let merged: Vec<_> = rows.iter().map(|r| r[1..5].to_vec()).collect();
    let row = |segment| {
        let counts = [2, segment, 4].map(Value::BigInt);
        [vec![Value::text("by_id")], counts.to_vec()].concat()
    };
    assert_eq!(merged, [row(4), row(5)]);
    let magic = |id| eng.catalog().cold_segment(id).unwrap().bytes()[..8].to_vec();
    assert_eq!([magic(4), magic(5)], [SEGMENT_MAGIC_V4, SEGMENT_MAGIC_V5]);
    assert_found(&eng, "by_id", 1..=8);
    let again = read_rows(eng.execute("COMPACT COLD SEGMENTS").unwrap());
    assert!(again.is_empty(), "{again:?}");
}

/// A layout that cannot be merged is reported once and holds back neither the
/// index's other layouts nor the other indexes.
#[test]
fn a_layout_that_fails_leaves_the_others_to_merge() {
    for broken in [
        &[SEGMENT_MAGIC_V4][..],
        &[SEGMENT_MAGIC_V4, SEGMENT_MAGIC_V5],
    ] {
        let mut eng = two_index_table();
        for (ns, magic) in [
            ([1, 2], SEGMENT_MAGIC_V4),
            ([3, 4], SEGMENT_MAGIC_V4),
            ([5, 6], SEGMENT_MAGIC_V5),
            ([7, 8], SEGMENT_MAGIC_V5),
        ] {
            let segment = attach(&mut eng, magic, "by_id", 0, ns);
            if ns[0] % 4 == 1 && broken.contains(&magic) {
                // a key its segment does not hold
                let astray = IndexKey::Int(90 + i64::from(segment));
                let mut catalog = eng.catalog().clone();
                let t = catalog.get_mut("t").unwrap();
                t.register_cold_locators("by_id", [(astray, cold(segment))])
                    .unwrap();
                eng.replace_catalog(catalog);
            }
        }
        for ns in [[1, 2], [3, 4]] {
            attach(&mut eng, SEGMENT_MAGIC_V5, "by_n", 1, ns);
        }
        let reports = eng.compact_cold_segments_with_target(u64::MAX).unwrap();
        let seen: Vec<_> = (reports.iter())
            .map(|(_, index, r)| {
                let failed = r.failed.as_ref().map(ToString::to_string);
                (index.as_str(), r.sources.clone(), failed)
            })
            .collect();
        let failed = seen[seen.len() - 2].2.clone().expect("the index failed");
        assert!(
            failed.contains("key=90 at segment 0"),
            "the first: {failed}"
        );
        let mut expected = vec![("by_id", vec![], Some(failed)), ("by_n", vec![4, 5], None)];
        if broken.len() == 1 {
            expected.insert(0, ("by_id", vec![2, 3], None));
        }
        assert_eq!(seen, expected);
        assert_found(&eng, "by_id", 1..=8);
        assert_found(&eng, "by_n", [10, 20, 30, 40]);
    }
}
