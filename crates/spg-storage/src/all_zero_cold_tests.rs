//! Cold segments whose rows hold all-zero dates and timestamps: which layout
//! each segment's rows are read in, compaction across layouts, promotion,
//! and the freezes that are refused.

use super::*;
use alloc::vec;

fn cold_table() -> Catalog {
    let mut c = Catalog::new();
    c.create_table(TableSchema::new(
        "t",
        vec![
            ColumnSchema::new("id", DataType::BigInt, false),
            ColumnSchema::new("d", DataType::Date, true),
            ColumnSchema::new("ts", DataType::Timestamp, true),
            ColumnSchema::new("tail", DataType::Text, true),
        ],
    ))
    .unwrap();
    let t = c.get_mut("t").unwrap();
    t.add_index("by_id".into(), "id").unwrap();
    t.add_index("by_d".into(), "d").unwrap();
    c
}

/// Rows of ordinary and NULL cells, what a release before 160 stores.
fn earlier_rows(from: i64) -> Vec<Row<'static>> {
    let row = |id, d, ts, tail: &str| {
        Row::new(vec![
            Value::BigInt(id),
            d,
            ts,
            Value::text(tail.to_string()),
        ])
    };
    vec![
        row(from, Value::Date(20_000), Value::Timestamp(1), "ordinary"),
        row(from + 1, Value::Null, Value::Timestamp(-1), "no date"),
        row(from + 2, Value::Date(-1), Value::Null, "no time"),
    ]
}

fn zero_rows(from: i64) -> Vec<Row<'static>> {
    let mut rows = earlier_rows(from);
    rows[0].values[1] = Value::ZeroDate;
    rows[1].values[2] = Value::ZeroTimestamp;
    rows
}

fn id_of(row: &Row<'_>) -> i64 {
    match row.values[0] {
        Value::BigInt(n) => n,
        ref other => panic!("{other:?}"),
    }
}

/// Load `rows` as a segment the release that wrote V4 left behind, with
/// `junk` bytes after each row's body.
fn load_v4(c: &mut Catalog, rows: &[Row<'static>], junk: usize) -> u32 {
    let schema = c.get("t").unwrap().schema().clone();
    let bodies = rows.iter().map(|r| {
        let mut body = Vec::new();
        encode_row_body_dense_at(r, &schema, 159, &mut body).unwrap();
        body.resize(body.len() + junk, 0);
        (id_of(r).cast_unsigned(), body)
    });
    let (mut bytes, _) = encode_segment(
        bodies.collect::<Vec<_>>().into_iter(),
        0.01,
        SEGMENT_PAGE_BYTES,
    )
    .unwrap();
    // the footer's checksum leaves the magic out
    bytes[..8].copy_from_slice(&segment::SEGMENT_MAGIC_V4);
    let id = c.load_segment_bytes(bytes).unwrap();
    assert_eq!(c.cold_segment(id).unwrap().codec_version(), 47);
    let cold = RowLocator::Cold {
        segment_id: id,
        page_offset: 0,
    };
    let keys: Vec<_> = rows
        .iter()
        .map(|r| (IndexKey::Int(id_of(r)), cold))
        .collect();
    let t = c.get_mut("t").unwrap();
    t.register_cold_locators("by_id", keys).unwrap();
    id
}

/// Insert `rows` and freeze them into a segment of this release.
fn freeze_v5(c: &mut Catalog, rows: &[Row<'static>]) -> u32 {
    let t = c.get_mut("t").unwrap();
    assert_eq!(t.rows().len(), 0, "a freeze takes the oldest hot rows");
    for r in rows {
        t.insert(r.clone()).unwrap();
    }
    let report = c.freeze_oldest_to_cold("t", "by_id", rows.len()).unwrap();
    assert_eq!(&report.segment_bytes[..8], b"SPGSEG\x05\x00");
    assert_eq!(
        c.cold_segment(report.segment_id).unwrap().codec_version(),
        160
    );
    report.segment_id
}

fn assert_reads(c: &Catalog, rows: &[Row<'static>]) {
    for r in rows {
        let key = IndexKey::Int(id_of(r));
        assert_eq!(
            c.lookup_by_pk("t", "by_id", &key).as_ref(),
            Some(r),
            "{key:?}"
        );
        let t = c.get("t").unwrap();
        let by_id = t.indices().iter().find(|i| i.name == "by_id").unwrap();
        for loc in by_id.lookup_eq(&key) {
            if let RowLocator::Cold { segment_id, .. } = *loc {
                let cold = c.resolve_cold_locator("t", segment_id, &key);
                assert_eq!(cold.as_ref(), Some(r), "{key:?} from segment {segment_id}");
            }
        }
    }
}

/// `c` written out and read back, its live segments loaded at their ids.
fn reopened(c: &Catalog) -> Catalog {
    let mut back = Catalog::deserialize(&c.serialize()).unwrap();
    for id in c.cold_segment_ids_global() {
        let bytes = c.cold_segment(id).unwrap().bytes().to_vec();
        back.load_segment_bytes_at(id, bytes).unwrap();
    }
    back
}

#[test]
fn compaction_reads_each_segment_in_its_own_layout() {
    type Load = fn(&mut Catalog) -> Vec<Row<'static>>;
    let v4_low: Load = |c| {
        load_v4(c, &earlier_rows(1), 0);
        earlier_rows(1)
    };
    let v4_high: Load = |c| {
        load_v4(c, &earlier_rows(11), 0);
        earlier_rows(11)
    };
    let v5_low: Load = |c| {
        freeze_v5(c, &zero_rows(1));
        zero_rows(1)
    };
    let v5_high: Load = |c| {
        freeze_v5(c, &zero_rows(11));
        zero_rows(11)
    };
    for (name, loads) in [
        ("V4 and V4", [v4_low, v4_high]),
        ("V4 and V5", [v4_low, v5_high]),
        ("V5 and V4", [v5_low, v4_high]),
        ("V5 and V5", [v5_low, v5_high]),
    ] {
        let mut c = cold_table();
        let rows: Vec<Row<'static>> = loads.iter().flat_map(|load| load(&mut c)).collect();
        assert_reads(&c, &rows);
        let report = c.compact_cold_segments("t", "by_id", u64::MAX).unwrap();
        assert_eq!(
            (report.sources.len(), report.merged_rows),
            (2, rows.len()),
            "{name}"
        );
        let merged = report.merged_segment_id.unwrap();
        assert_eq!(c.cold_segment_ids_global(), [merged], "{name}");
        assert_eq!(
            c.cold_segment(merged).unwrap().codec_version(),
            160,
            "{name}"
        );
        assert_reads(&c, &rows);
        let mut c = reopened(&c);
        assert_reads(&c, &rows);

        // back to the hot tier, and frozen again
        for r in &rows {
            let at = c
                .promote_cold_row("t", "by_id", &IndexKey::Int(id_of(r)))
                .unwrap();
            let hot = at.and_then(|i| c.get("t").unwrap().rows().get(i).cloned());
            assert_eq!(hot.as_ref(), Some(r), "{name}");
        }
        assert_reads(&c, &rows);
        let again = c.freeze_oldest_to_cold("t", "by_id", rows.len()).unwrap();
        assert_eq!(
            c.cold_segment(again.segment_id).unwrap().codec_version(),
            160
        );
        assert_eq!(c.get("t").unwrap().rows().len(), 0);
        assert_reads(&reopened(&c), &rows);
    }
}

#[test]
fn a_segment_with_a_row_that_does_not_fill_its_cell_is_left_out() {
    let mut c = cold_table();
    let good = freeze_v5(&mut c, &zero_rows(1));
    let bad = load_v4(&mut c, &earlier_rows(11), 1);
    let before = c.serialize();
    let report = c.compact_cold_segments("t", "by_id", u64::MAX).unwrap();
    assert_eq!(
        (report.merged_segment_id, report.left_out),
        (None, vec![bad])
    );
    assert_eq!(c.serialize(), before, "no locator moved");
    assert_eq!(c.cold_segment_ids_global(), [good, bad]);

    let old = load_v4(&mut c, &earlier_rows(21), 0);
    let bytes = c.cold_segment(bad).unwrap().bytes().to_vec();
    let report = c.compact_cold_segments("t", "by_id", u64::MAX).unwrap();
    assert_eq!(
        (report.sources, report.left_out),
        (vec![good, old], vec![bad])
    );
    let merged = report.merged_segment_id.unwrap();
    assert_eq!(c.cold_segment_ids_global(), [bad, merged]);
    assert_eq!(c.cold_segment(bad).unwrap().bytes(), bytes);
    assert_reads(&c, &zero_rows(1));
    assert_reads(&c, &earlier_rows(21));

    // with one segment left to merge, another pass rewrites nothing
    let before = c.serialize();
    let report = c.compact_cold_segments("t", "by_id", u64::MAX).unwrap();
    assert_eq!(
        (report.merged_segment_id, report.left_out),
        (None, vec![bad])
    );
    assert_eq!(c.serialize(), before);
}

#[test]
fn a_freeze_by_an_all_zero_key_changes_nothing() {
    let mut c = cold_table();
    let t = c.get_mut("t").unwrap();
    for r in [&earlier_rows(1)[0], &earlier_rows(5)[2], &zero_rows(9)[0]] {
        t.insert(r.clone()).unwrap();
    }
    let before = c.serialize();
    let refused = c.freeze_oldest_to_cold("t", "by_d", 3);
    assert!(
        matches!(&refused, Err(StorageError::Corrupt(m)) if m.contains("requires IndexKey::Int")),
        "{refused:?}"
    );
    let slice = c.prepare_freeze_slice("t", "by_d", 0..3);
    assert!(
        matches!(&slice, Err(StorageError::Corrupt(m)) if m.contains("requires IndexKey::Int")),
        "{slice:?}"
    );
    assert!(
        c.serialize() == before,
        "rows, keys and locators stay as they were"
    );
    assert_eq!(c.cold_segment_slot_count(), 0);
    // an ordinary date still freezes by that index
    c.freeze_oldest_to_cold("t", "by_d", 2).unwrap();
    let key = IndexKey::Int(20_000);
    assert_eq!(
        c.lookup_by_pk("t", "by_d", &key),
        Some(earlier_rows(1)[0].clone())
    );
    let left = c.lookup_by_pk("t", "by_d", &IndexKey::ZeroDate);
    assert_eq!(left, Some(zero_rows(9)[0].clone()));
}

#[test]
fn slices_freeze_all_zero_payloads() {
    let mut c = cold_table();
    let rows = zero_rows(1);
    for r in &rows {
        c.get_mut("t").unwrap().insert(r.clone()).unwrap();
    }
    let slices = [0..2, 2..3].map(|r| c.prepare_freeze_slice("t", "by_id", r).unwrap());
    let report = c
        .commit_freeze_slices("t", "by_id", slices.to_vec())
        .unwrap();
    assert_eq!(
        c.cold_segment(report.segment_id).unwrap().codec_version(),
        160
    );
    assert_reads(&reopened(&c), &rows);
}
