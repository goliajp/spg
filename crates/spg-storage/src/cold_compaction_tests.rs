//! Which cold segments a compaction merges, and that every row body stays the
//! bytes it was.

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

/// A segment header and the catalog version whose row layout is under it.
#[derive(Clone, Copy)]
struct Layout {
    magic: [u8; 8],
    version: u8,
    codec: u8,
}

const V1: Layout = Layout {
    magic: segment::SEGMENT_MAGIC,
    version: 0,
    codec: 0,
};
const V3: Layout = Layout {
    magic: segment::SEGMENT_MAGIC_V3,
    version: 46,
    codec: 46,
};
/// As 9.1.0 wrote it: catalog version 105's rows.
const V4: Layout = Layout {
    magic: segment::SEGMENT_MAGIC_V4,
    version: 105,
    codec: 47,
};
const V5: Layout = Layout {
    magic: segment::SEGMENT_MAGIC_V5,
    version: FILE_VERSION,
    codec: 160,
};

impl Layout {
    fn load(self, c: &mut Catalog, rows: &[Row<'static>]) -> u32 {
        self.load_paged(c, rows, SEGMENT_PAGE_BYTES)
    }

    /// `rows` as one segment of this layout, referenced by the index.
    fn load_paged(self, c: &mut Catalog, rows: &[Row<'static>], page: u32) -> u32 {
        let schema = c.get("t").unwrap().schema().clone();
        let bodies: Vec<_> = rows
            .iter()
            .map(|r| {
                let mut body = Vec::new();
                encode_row_body_dense_at(r, &schema, self.version, &mut body).unwrap();
                (i64::from(id_of(r)).cast_unsigned(), body)
            })
            .collect();
        let (mut bytes, _) = encode_segment(bodies.into_iter(), 0.01, page).unwrap();
        // the footer's checksum leaves the magic out
        bytes[..8].copy_from_slice(&self.magic);
        let segment_id = c.load_segment_bytes(bytes).unwrap();
        assert_eq!(
            c.cold_segment(segment_id).unwrap().codec_version(),
            self.codec
        );
        let keys = rows.iter().map(|r| (key(id_of(r)), cold(segment_id)));
        let t = c.get_mut("t").unwrap();
        t.register_cold_locators("by_id", keys).unwrap();
        segment_id
    }
}

fn cold(segment_id: u32) -> RowLocator {
    RowLocator::Cold {
        segment_id,
        page_offset: 0,
    }
}

fn id_of(r: &Row<'_>) -> i32 {
    let Value::Int(n) = r.values[0] else {
        panic!("{r:?}");
    };
    n
}

fn compact(c: &mut Catalog) -> CompactReport {
    c.compact_cold_segments("t", "by_id", u64::MAX).unwrap()
}

/// The segment the index finds key `n` in, its layout, and the row's bytes.
fn stored(c: &Catalog, n: i32) -> (u32, u8, Vec<u8>) {
    let t = c.get("t").unwrap();
    let by_id = t.indices().iter().find(|i| i.name == "by_id").unwrap();
    let RowLocator::Cold { segment_id, .. } = *by_id.lookup_eq(&key(n)).iter().next().unwrap()
    else {
        panic!("{n} is hot");
    };
    let segment = c.cold_segment(segment_id).unwrap();
    let body = segment.lookup(i64::from(n).cast_unsigned()).unwrap();
    (segment_id, segment.codec_version(), body)
}

/// Merges `old`, which hold the rows of keys 1 to `keys`, and checks that each
/// keeps its bytes and the layout they are read in.
fn assert_merges_verbatim(c: &mut Catalog, old: &[u32], keys: i32) -> CompactReport {
    let before: Vec<_> = (1..=keys).map(|n| stored(c, n)).collect();
    let magic = c.cold_segment(old[0]).unwrap().bytes()[..8].to_vec();
    let report = compact(c);
    assert_eq!(report.sources, old);
    let merged = report.merged_segment_id.unwrap();
    assert_eq!(report.merged_segment_bytes[..8], magic);
    for (n, (_, codec, body)) in (1..).zip(before) {
        assert_eq!(stored(c, n), (merged, codec, body), "key {n}");
    }
    report
}

fn numeric_type(scale: i16) -> DataType {
    DataType::Numeric {
        precision: 10,
        scale,
    }
}

fn notes(ids: core::ops::RangeInclusive<i32>) -> Vec<Row<'static>> {
    ids.map(|n| row(n, vec![Value::text(format!("n{n}"))]))
        .collect()
}

fn note_table() -> Catalog {
    table(vec![id(), column("note", DataType::Text)])
}

#[test]
fn segments_of_one_layout_merge_into_one_of_that_layout() {
    for layout in [V1, V3, V4, V5] {
        let mut c = note_table();
        let rows = notes(1..=6);
        let old = [&rows[..3], &rows[3..]].map(|r| layout.load(&mut c, r));
        let report = assert_merges_verbatim(&mut c, &old, 6);
        assert_eq!((report.merged_rows, report.deleted_rows_pruned), (6, 0));
        for (n, r) in (1..).zip(&rows) {
            let read = c.lookup_by_pk("t", "by_id", &key(n));
            assert_eq!(read.as_ref(), Some(r), "{}", layout.codec);
        }
        assert_eq!(compact(&mut c).merged_segment_id, None, "nothing to do");
    }
}

#[test]
fn segments_of_two_layouts_stay_apart() {
    for pair in [[V4, V5], [V5, V4], [V3, V4], [V1, V3]] {
        let mut c = note_table();
        let rows = notes(1..=2);
        let old = [(0, 0..1), (1, 1..2)].map(|(at, r): (usize, _)| pair[at].load(&mut c, &rows[r]));
        let before = c.serialize();
        let report = compact(&mut c);
        assert_eq!(report.merged_segment_id, None);
        assert_eq!(c.serialize(), before, "no locator moved");
        assert_eq!(c.cold_segment_ids_global(), old);
    }
}

#[test]
fn each_layout_with_two_segments_gets_one_merged_segment() {
    let mut c = note_table();
    let rows = notes(1..=4);
    for (r, layout) in rows.chunks(1).zip([V5, V4, V5, V4]) {
        layout.load(&mut c, r);
    }
    let versions = |c: &Catalog| c.mergeable_cold_versions("t", "by_id", u64::MAX);
    assert_eq!(versions(&c), [47, 160]);
    let before = [1, 2, 3, 4].map(|n| stored(&c, n));
    let newer = c.compact_cold_segments_of_version("t", "by_id", u64::MAX, 160);
    assert_eq!(newer.unwrap().sources, [0, 2]);
    assert_eq!(versions(&c), [47]);
    // no version named: the oldest that has two
    assert_eq!(compact(&mut c).sources, [1, 3]);
    assert_eq!(versions(&c), [] as [u8; 0]);
    assert_eq!(c.cold_segment_ids_global(), [4, 5]);
    for (n, (_, codec, body)) in (1..).zip(before) {
        let segment = if codec == 160 { 4 } else { 5 };
        assert_eq!(stored(&c, n), (segment, codec, body));
    }
    assert_eq!(c.mergeable_cold_versions("t", "none", 1), [] as [u8; 0]);
}

/// A V1 file is refused unless it is as long as its pages say, so no row of
/// the merged segment may need a page of its own.
#[test]
fn a_merged_v1_segment_loads_whatever_the_size_of_its_rows() {
    let long = |n| row(n, vec![Value::text("x".repeat(3000))]);
    let rows: Vec<_> = (1..=8).map(long).collect();
    let mut c = note_table();
    let old = [&rows[..4], &rows[4..]].map(|r| V1.load(&mut c, r));
    let report = assert_merges_verbatim(&mut c, &old, 8);
    let merged = OwnedSegment::from_bytes(report.merged_segment_bytes).unwrap();
    assert_eq!((merged.meta().num_pages, merged.meta().num_rows), (8, 8));

    let mut c = note_table();
    let wide = row(2, vec![Value::text("y".repeat(6000))]);
    let old = [
        V1.load(&mut c, &rows[..1]),
        V1.load_paged(&mut c, core::slice::from_ref(&wide), 8192),
    ];
    let report = assert_merges_verbatim(&mut c, &old, 2);
    let merged = OwnedSegment::from_bytes(report.merged_segment_bytes).unwrap();
    assert_eq!(merged.meta().page_size_bytes, 8192);
    assert_eq!(c.lookup_by_pk("t", "by_id", &key(2)), Some(wide));
}

/// Read without the form byte before its numeric, this row has the length it
/// should, as another row.
#[test]
fn a_numeric_row_that_reads_at_the_wrong_layout_keeps_its_bytes() {
    let mut c = table(vec![
        id(),
        column("n", numeric_type(1)),
        column("note", DataType::Text),
    ]);
    let cell = Value::Numeric {
        scaled: 95,
        scale: 1,
        kind: NumericKind::Finite,
    };
    let rows = [1, 2].map(|n| row(n, vec![cell.clone(), Value::text("")]));
    let old = [&rows[..1], &rows[1..]].map(|r| V4.load(&mut c, r));
    let schema = c.get("t").unwrap().schema().clone();
    let (read, used) = decode_row_body_dense(&stored(&c, 1).2, &schema, 47).unwrap();
    assert_eq!(used, stored(&c, 1).2.len(), "the length does not tell");
    assert_ne!(read, rows[0]);
    assert_merges_verbatim(&mut c, &old, 2);
}

/// A ninth column widens the NULL bitmap by a byte: rows frozen before it
/// read at their full length, as other rows.
#[test]
fn rows_frozen_before_a_ninth_column_keep_their_bytes() {
    for layout in [V4, V5] {
        let mut columns = vec![id()];
        columns.extend((2..8).map(|n| column(&format!("c{n}"), DataType::Int)));
        columns.push(column("b", DataType::Bytes));
        let mut c = table(columns);
        let rows = [1, 2, 3].map(|n| {
            let mut rest = vec![Value::Null; 6];
            rest.push(Value::Bytes(vec![0].into()));
            row(n, rest)
        });
        let old = [&rows[..1], &rows[1..]].map(|r| layout.load(&mut c, r));
        let t = c.get_mut("t").unwrap();
        t.add_column(column("c9", DataType::Int), Value::Null);
        let schema = c.get("t").unwrap().schema().clone();
        let body = stored(&c, 3).2;
        assert_eq!(body, [0x7E, 3, 0, 0, 0, 1, 0, 0]);
        let (read, used) = decode_row_body_dense(&body, &schema, layout.codec).unwrap();
        assert_eq!((used, id_of(&read)), (8, 1 << 24));
        assert_merges_verbatim(&mut c, &old, 3);
    }
}

#[test]
fn rows_frozen_before_a_column_between_theirs_keep_their_bytes() {
    let mut c = table(vec![id(), column("b", DataType::Bytes)]);
    let bytes = || Value::Bytes(vec![1, 0, 0, 0].into());
    let rows = [1, 2].map(|n| row(n, vec![bytes()]));
    let old = [&rows[..1], &rows[1..]].map(|r| V4.load(&mut c, r));
    let t = c.get_mut("t").unwrap();
    t.add_column_at(1, column("d", DataType::Date), Value::Null);
    let schema = c.get("t").unwrap().schema().clone();
    let body = stored(&c, 1).2;
    let (read, used) = decode_row_body_dense(&body, &schema, 47).unwrap();
    assert_eq!((used, &read.values[1]), (body.len(), &Value::Date(65_540)));
    assert_merges_verbatim(&mut c, &old, 2);
}

/// One key with a locator in each source resolves to the first before the
/// merge and after it.
#[test]
fn a_key_in_two_segments_keeps_the_row_it_resolved_to() {
    let mut c = note_table();
    let text = |n, s: &str| row(n, vec![Value::text(s.to_string())]);
    let old = [text(1, "first"), text(1, "second")].map(|r| V5.load(&mut c, &[r]));
    let report = assert_merges_verbatim(&mut c, &old, 1);
    assert_eq!((report.merged_rows, report.deleted_rows_pruned), (1, 1));
    let read = c.lookup_by_pk("t", "by_id", &key(1));
    assert_eq!(read, Some(text(1, "first")));
}

#[test]
fn a_locator_its_segment_does_not_hold_fails_and_changes_nothing() {
    let mut c = table(vec![id(), column("note", DataType::Text)]);
    let rows: Vec<_> = (1..=2).map(|n| row(n, vec![Value::text("a")])).collect();
    let segment_id = V5.load(&mut c, &rows[..1]);
    V5.load(&mut c, &rows[1..]);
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
