//! The cold segments a 9.1.0 database left are read, compacted with each
//! other and with a new one, and keep every date and timestamp.
//!
//! `xtests/upgrade-fixtures/cold-segments-910` holds the two files of
//! spg-embedded 9.1.0 after
//!
//! ```text
//!   CREATE TABLE t (id int PRIMARY KEY, d date, at timestamptz, ts timestamp, note text)
//!   INSERT INTO t VALUES
//!     (1, '2024-02-29', '2024-02-29 01:02:03.456789+00', '1969-12-31 23:59:59', 'one'),
//!     (2, NULL, NULL, '2000-01-01', 'two'),
//!     (3, '1969-12-31', '1970-01-01 00:00:00+00', NULL, 'three'),
//!     (4, '0001-01-01', NULL, 'infinity', 'four'), …
//! ```
//!
//! and two freezes by the primary key, of two rows each.

use spg_storage::{Catalog, ColumnSchema, DataType, IndexKey, Row, RowLocator, TableSchema, Value};

fn row(
    id: i32,
    d: Value<'static>,
    at: Value<'static>,
    ts: Value<'static>,
    n: &str,
) -> Row<'static> {
    let note = Value::Text(n.to_string().into());
    Row::new(vec![Value::Int(id), d, at, ts, note])
}

fn frozen_by_910() -> Vec<Row<'static>> {
    let at = Value::Timestamp(1_709_168_523_456_789);
    vec![
        row(
            1,
            Value::Date(19_782),
            at,
            Value::Timestamp(-1_000_000),
            "one",
        ),
        row(
            2,
            Value::Null,
            Value::Null,
            Value::Timestamp(946_684_800_000_000),
            "two",
        ),
        row(
            3,
            Value::Date(-1),
            Value::Timestamp(0),
            Value::Null,
            "three",
        ),
        row(
            4,
            Value::Date(-719_162),
            Value::Null,
            Value::Timestamp(i64::MAX),
            "four",
        ),
    ]
}

fn opened() -> Catalog {
    let column = |name, ty| ColumnSchema::new(name, ty, true);
    let mut c = Catalog::new();
    c.create_table(TableSchema::new(
        "t",
        vec![
            ColumnSchema::new("id", DataType::Int, false),
            column("d", DataType::Date),
            column("at", DataType::Timestamptz),
            column("ts", DataType::Timestamp),
            column("note", DataType::Text),
        ],
    ))
    .unwrap();
    c.get_mut("t")
        .unwrap()
        .add_index("t_pkey".into(), "id")
        .unwrap();
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../xtests/upgrade-fixtures/cold-segments-910"
    );
    for (file, ids) in [("seg_0.spg", [1, 2]), ("seg_1.spg", [3, 4])] {
        let bytes = std::fs::read(format!("{dir}/{file}")).unwrap();
        assert_eq!(&bytes[..8], b"SPGSEG\x04\x00", "{file}");
        let segment_id = c.load_segment_bytes(bytes).unwrap();
        let cold = RowLocator::Cold {
            segment_id,
            page_offset: 0,
        };
        let keys = ids.map(|id| (IndexKey::Int(id), cold));
        let t = c.get_mut("t").unwrap();
        t.register_cold_locators("t_pkey", keys).unwrap();
    }
    c
}

fn assert_reads(c: &Catalog, rows: &[Row<'static>]) {
    for (id, r) in (1..).zip(rows) {
        let read = c.lookup_by_pk("t", "t_pkey", &IndexKey::Int(id));
        assert_eq!(read.as_ref(), Some(r));
    }
}

#[test]
fn segments_of_910_compact_with_each_other_and_with_a_new_one() {
    let mut c = opened();
    let mut rows = frozen_by_910();
    assert_reads(&c, &rows);
    let first = c.compact_cold_segments("t", "t_pkey", u64::MAX).unwrap();
    assert_eq!((first.sources, first.merged_rows), (vec![0, 1], 4));
    assert_eq!(&first.merged_segment_bytes[..8], b"SPGSEG\x05\x00");
    assert_reads(&c, &rows);

    let mut c = opened();
    rows.push(row(
        5,
        Value::ZeroDate,
        Value::ZeroTimestamp,
        Value::ZeroTimestamp,
        "five",
    ));
    c.get_mut("t").unwrap().insert(rows[4].clone()).unwrap();
    c.freeze_oldest_to_cold("t", "t_pkey", 1).unwrap();
    let all = c.compact_cold_segments("t", "t_pkey", u64::MAX).unwrap();
    assert_eq!((all.sources, all.merged_rows), (vec![0, 1, 2], 5));
    assert_reads(&c, &rows);
    let at = c
        .promote_cold_row("t", "t_pkey", &IndexKey::Int(1))
        .unwrap();
    assert_eq!(at, Some(0));
    assert_reads(&c, &rows);
}
