//! Which cold segments a compaction rewrites and which it leaves as they are.

use super::*;
use alloc::vec;

fn table(columns: Vec<ColumnSchema>) -> Catalog {
    let mut c = Catalog::new();
    c.create_table(TableSchema::new("t", columns)).unwrap();
    let t = c.get_mut("t").unwrap();
    t.add_index("by_id".into(), "id").unwrap();
    c
}

fn id() -> ColumnSchema {
    ColumnSchema::new("id", DataType::Int, false)
}

fn column(name: &str, ty: DataType) -> ColumnSchema {
    ColumnSchema::new(name, ty, true)
}

fn key(n: i32) -> IndexKey {
    IndexKey::Int(i64::from(n))
}

fn row(n: i32, rest: Vec<Value<'static>>) -> Row<'static> {
    let mut values = vec![Value::Int(n)];
    values.extend(rest);
    Row::new(values)
}

/// `rows` as one segment under `magic`, in the row layout `version` writes.
fn load(c: &mut Catalog, rows: &[Row<'static>], magic: [u8; 8], version: u8) -> u32 {
    let schema = c.get("t").unwrap().schema().clone();
    let mut bodies = Vec::new();
    let mut keys = Vec::new();
    for r in rows {
        let Value::Int(n) = r.values[0] else {
            panic!("{r:?}");
        };
        let mut body = Vec::new();
        encode_row_body_dense_at(r, &schema, version, &mut body).unwrap();
        bodies.push((i64::from(n).cast_unsigned(), body));
        keys.push(key(n));
    }
    let (mut bytes, _) = encode_segment(bodies.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    // the footer's checksum leaves the magic out
    bytes[..8].copy_from_slice(&magic);
    let segment_id = c.load_segment_bytes(bytes).unwrap();
    let cold = RowLocator::Cold {
        segment_id,
        page_offset: 0,
    };
    let t = c.get_mut("t").unwrap();
    t.register_cold_locators("by_id", keys.into_iter().map(|k| (k, cold)))
        .unwrap();
    segment_id
}

/// A segment as 9.1.0 wrote it: the V4 magic over catalog version 105's rows.
fn load_910(c: &mut Catalog, rows: &[Row<'static>]) -> u32 {
    load(c, rows, segment::SEGMENT_MAGIC_V4, 105)
}

fn load_new(c: &mut Catalog, rows: &[Row<'static>]) -> u32 {
    load(c, rows, segment::SEGMENT_MAGIC_V5, FILE_VERSION)
}

fn compact(c: &mut Catalog) -> CompactReport {
    c.compact_cold_segments("t", "by_id", u64::MAX).unwrap()
}

fn payload(c: &Catalog, segment: u32, n: i32) -> Vec<u8> {
    let k = i64::from(n).cast_unsigned();
    c.cold_segment(segment).unwrap().lookup(k).unwrap()
}

fn numeric(scaled: i128, scale: u16) -> Value<'static> {
    Value::Numeric {
        scaled,
        scale,
        kind: NumericKind::Finite,
    }
}

fn numeric_type(scale: i16) -> DataType {
    DataType::Numeric {
        precision: 10,
        scale,
    }
}

/// Read without the form byte, each of these rows has the length it should.
#[test]
fn a_numeric_row_that_reads_at_the_wrong_layout_keeps_its_bytes() {
    let wide = "x".repeat(257);
    for (scale, cell, note) in [(1, numeric(95, 1), ""), (2, numeric(1234, 2), &*wide)] {
        let mut c = table(vec![
            id(),
            column("n", numeric_type(scale)),
            column("note", DataType::Text),
        ]);
        let rows = [1, 2].map(|n| row(n, vec![cell.clone(), Value::text(note.to_string())]));
        let old = [&rows[..1], &rows[1..]].map(|r| load_910(&mut c, r));
        let before = old.map(|s| c.cold_segment(s).unwrap().bytes().to_vec());
        let schema = c.get("t").unwrap().schema().clone();
        let body = payload(&c, old[0], 1);
        let (_, used) = decode_row_body_dense(&body, &schema, 47).unwrap();
        assert_eq!(used, body.len(), "the length alone does not tell");

        let report = compact(&mut c);
        assert_eq!(
            (report.merged_segment_id, report.left_out),
            (None, old.to_vec())
        );
        let after = old.map(|s| c.cold_segment(s).unwrap().bytes().to_vec());
        assert_eq!(after, before);
    }
}

#[test]
fn every_type_whose_cells_hold_the_form_byte_is_left_out() {
    let num = || Some(alloc::boxed::Box::new(numeric(95, 1)));
    let range = |kind| Value::Range {
        kind,
        lower: num(),
        upper: None,
        lower_inc: true,
        upper_inc: false,
        empty: false,
    };
    let multirange = |kind| Value::Multirange {
        kind,
        ranges: vec![RangeSpan {
            lower: num(),
            upper: None,
            lower_inc: true,
            upper_inc: false,
            empty: false,
        }],
    };
    let user = RangeKind::Sub(RangeSub::Numeric, 1);
    let elements = Value::NumericArray(vec![
        NumericCell::from_value(&numeric(95, 1)),
        None,
        NumericCell::from_value(&numeric(7, 300)),
    ]);
    for (ty, cell, left_out) in [
        (numeric_type(1), numeric(95, 1), true),
        (DataType::Range(RangeKind::Num), range(RangeKind::Num), true),
        (DataType::Range(user), range(user), true),
        (
            DataType::Multirange(RangeKind::Num),
            multirange(RangeKind::Num),
            true,
        ),
        (DataType::Multirange(user), multirange(user), true),
        (DataType::NumericArray, elements, false),
        (
            DataType::Range(RangeKind::Int4),
            Value::Range {
                kind: RangeKind::Int4,
                lower: Some(alloc::boxed::Box::new(Value::Int(1))),
                upper: None,
                lower_inc: true,
                upper_inc: false,
                empty: false,
            },
            false,
        ),
    ] {
        let mut c = table(vec![id(), column("n", ty)]);
        // a NULL cell reads the same in both layouts; the column decides
        let rows = [row(1, vec![Value::Null]), row(2, vec![cell])];
        let old = [&rows[..1], &rows[1..]].map(|r| load_910(&mut c, r));
        let report = compact(&mut c);
        if left_out {
            assert_eq!(report.left_out, old, "{ty:?}");
            assert_eq!(c.cold_segment_ids_global(), old, "{ty:?}");
            continue;
        }
        assert_eq!((report.sources, report.left_out), (old.to_vec(), vec![]));
        for (n, r) in (1..).zip(&rows) {
            let read = c.lookup_by_pk("t", "by_id", &key(n));
            assert_eq!(read.as_ref(), Some(r), "{ty:?}");
        }
    }
}

/// New numeric segments go on merging beside old ones.
#[test]
fn new_numeric_segments_merge_around_the_old_ones() {
    let mut c = table(vec![id(), column("n", numeric_type(2))]);
    let rows: Vec<_> = (1..=4).map(|n| row(n, vec![numeric(1234, 2)])).collect();
    let first = load_new(&mut c, &rows[..1]);
    let old = [load_910(&mut c, &rows[1..2]), load_910(&mut c, &rows[2..3])];
    let last = load_new(&mut c, &rows[3..]);
    let report = compact(&mut c);
    assert_eq!(
        (report.sources, report.left_out),
        (vec![first, last], old.to_vec())
    );
    let merged = report.merged_segment_id.unwrap();
    assert_eq!(c.cold_segment_ids_global(), [old[0], old[1], merged]);
    for n in [1, 4] {
        let read = c.lookup_by_pk("t", "by_id", &key(n));
        assert_eq!(read.as_ref(), Some(&rows[n as usize - 1]));
    }
    assert_eq!(compact(&mut c).merged_segment_id, None, "nothing to do");
}

#[test]
fn rows_frozen_before_a_column_was_added_stay_as_they_are() {
    type Load = fn(&mut Catalog, &[Row<'static>]) -> u32;
    for (name, load) in [("V4", load_910 as Load), ("V5", load_new as Load)] {
        let mut c = table(vec![id(), column("note", DataType::Text)]);
        let narrow: Vec<_> = (1..=2).map(|n| row(n, vec![Value::text("a")])).collect();
        let old = [load(&mut c, &narrow[..1]), load(&mut c, &narrow[1..])];
        let before = old.map(|s| c.cold_segment(s).unwrap().bytes().to_vec());
        let t = c.get_mut("t").unwrap();
        t.add_column(column("extra", DataType::Date), Value::Null);
        let report = compact(&mut c);
        assert_eq!(
            (report.merged_segment_id, report.left_out),
            (None, old.to_vec()),
            "{name}"
        );

        let wide: Vec<_> = (3..=4)
            .map(|n| row(n, vec![Value::text("b"), Value::Date(n)]))
            .collect();
        let new = [load(&mut c, &wide[..1]), load(&mut c, &wide[1..])];
        let report = compact(&mut c);
        assert_eq!(
            (report.sources, report.left_out),
            (new.to_vec(), old.to_vec()),
            "{name}"
        );
        for r in &wide {
            let Value::Int(n) = r.values[0] else {
                panic!("{r:?}");
            };
            let read = c.lookup_by_pk("t", "by_id", &key(n));
            assert_eq!(read.as_ref(), Some(r), "{name}");
        }
        let after = old.map(|s| c.cold_segment(s).unwrap().bytes().to_vec());
        assert_eq!(after, before, "{name}");
    }
}

/// The dropped cell's bytes read as the length of the text after it.
#[test]
fn a_row_frozen_before_a_column_was_dropped_is_not_rewritten_as_another() {
    let mut c = table(vec![
        id(),
        column("d", DataType::Date),
        column("gone", DataType::Int),
        column("note", DataType::Text),
    ]);
    let rows = [1, 2].map(|n| {
        let rest = vec![Value::Date(1), Value::Int(5), Value::text("x")];
        row(n, rest)
    });
    let old = [&rows[..1], &rows[1..]].map(|r| load_910(&mut c, r));
    c.get_mut("t").unwrap().drop_column(2);
    let schema = c.get("t").unwrap().schema().clone();
    let body = payload(&c, old[0], 1);
    let (_, used) = decode_row_body_dense(&body, &schema, 47).unwrap();
    assert_eq!(used, body.len(), "the length alone does not tell");
    let report = compact(&mut c);
    assert_eq!(report.left_out, old);
    assert_eq!(payload(&c, old[0], 1), body);
}

/// Locators of one key in two segments, the first left out only once its
/// next row is read: the merge takes the row from the second.
#[test]
fn a_key_in_two_segments_is_merged_from_the_one_that_can_be() {
    let mut c = table(vec![id(), column("d", DataType::Date)]);
    let date = |n, d| row(n, vec![Value::Date(d)]);
    let mixed = [row(1, vec![Value::Null]), date(2, 5)];
    // the second row has no form byte before its date
    let bad = load(&mut c, &mixed, segment::SEGMENT_MAGIC_V5, 105);
    let new = [date(1, 7), date(3, 7)].map(|r| load_new(&mut c, &[r]));
    let report = compact(&mut c);
    assert_eq!((report.sources, report.merged_rows), (new.to_vec(), 2));
    assert_eq!(report.left_out, [bad]);
    let merged = report.merged_segment_id.unwrap();
    let read = c.resolve_cold_locator("t", merged, &key(1));
    assert_eq!(read, Some(date(1, 7)));
}

#[test]
fn a_locator_its_segment_does_not_hold_fails_and_changes_nothing() {
    let mut c = table(vec![id(), column("note", DataType::Text)]);
    let rows: Vec<_> = (1..=2).map(|n| row(n, vec![Value::text("a")])).collect();
    let segment_id = load_new(&mut c, &rows[..1]);
    load_new(&mut c, &rows[1..]);
    let astray = RowLocator::Cold {
        segment_id,
        page_offset: 0,
    };
    let t = c.get_mut("t").unwrap();
    t.register_cold_locators("by_id", [(key(9), astray)])
        .unwrap();
    let before = c.serialize();
    let refused = c.compact_cold_segments("t", "by_id", u64::MAX);
    assert!(
        matches!(&refused, Err(StorageError::Corrupt(m)) if m.contains("lookup missed")),
        "{refused:?}"
    );
    assert_eq!(c.serialize(), before);
    assert_eq!(c.cold_segment_count(), 2);
}
