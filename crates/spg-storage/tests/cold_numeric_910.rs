//! Cold rows with a NUMERIC that a 9.1.0 database left keep every byte when
//! their table is compacted: the release put a form byte before each numeric
//! and a magic on the segment that says there is none, so nothing read from
//! them may be written back.
//!
//! `xtests/upgrade-fixtures/cold-numeric-910` is the directory spg-embedded
//! 9.1.0 left after
//!
//! ```text
//!   CREATE TABLE a_good (id int PRIMARY KEY, at timestamp, note text)
//!   INSERT INTO a_good VALUES (1, '2024-02-29 12:00:00', 'one'), (2, NULL, 'two'),
//!     (3, '1969-12-31', 'three'), (4, '2000-01-01', 'four')
//!   CREATE TABLE b_price (id int PRIMARY KEY, price numeric(10,2))
//!   INSERT INTO b_price VALUES (1, 12.34), (2, 5.00), (3, -0.01), (4, NULL)
//!   CREATE TABLE c_tail (id int PRIMARY KEY, n numeric(10,1), note text)
//!   INSERT INTO c_tail VALUES (1, 9.5, ''), (2, 9.5, '')
//!   CREATE TABLE d_wide (id int PRIMARY KEY, n numeric(10,2), note text)
//!   INSERT INTO d_wide VALUES (1, 12.34, 257 times 'x'), (2, 12.34, 257 times 'x')
//! ```
//!
//! two freezes of each table by its primary key, in that order and of half
//! the rows each, and a checkpoint.

use spg_storage::{
    Catalog, ColumnSchema, DataType, IndexKey, RowLocator, TableSchema, decode_row_body_dense,
};

fn numeric(scale: i16) -> DataType {
    DataType::Numeric {
        precision: 10,
        scale,
    }
}

/// A catalog with `table` alone, its two segments of 9.1.0 loaded.
fn opened(table: &str, columns: &[(&str, DataType)], segments: [u32; 2], rows: i64) -> Catalog {
    let mut schema = vec![ColumnSchema::new("id", DataType::Int, false)];
    schema.extend((columns.iter()).map(|(name, ty)| ColumnSchema::new(*name, *ty, true)));
    let mut c = Catalog::new();
    c.create_table(TableSchema::new(table, schema)).unwrap();
    let t = c.get_mut(table).unwrap();
    t.add_index("pkey".into(), "id").unwrap();
    let mut first = 1;
    for id in segments {
        let segment_id = c.load_segment_bytes(file(id)).unwrap();
        let cold = RowLocator::Cold {
            segment_id,
            page_offset: 0,
        };
        let keys = (first..first + rows).map(|n| (IndexKey::Int(n), cold));
        let t = c.get_mut(table).unwrap();
        t.register_cold_locators("pkey", keys).unwrap();
        first += rows;
    }
    c
}

fn file(segment: u32) -> Vec<u8> {
    let path = format!(
        "{}/../../xtests/upgrade-fixtures/cold-numeric-910/d.spg/segments/seg_{segment}.spg",
        env!("CARGO_MANIFEST_DIR")
    );
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..8], b"SPGSEG\x04\x00", "segment {segment}");
    bytes
}

#[test]
fn numeric_rows_of_910_are_merged_byte_for_byte() {
    let text = || ("note", DataType::Text);
    for (table, columns, segments, rows, fits) in [
        ("b_price", vec![("price", numeric(2))], [2, 3], 2, false),
        // read without the form byte, these rows have the length they should
        ("c_tail", vec![("n", numeric(1)), text()], [4, 5], 1, true),
        ("d_wide", vec![("n", numeric(2)), text()], [6, 7], 1, true),
    ] {
        let mut c = opened(table, &columns, segments, rows);
        let schema = c.get(table).unwrap().schema().clone();
        let keys = 1..=2 * rows.cast_unsigned();
        let body = |c: &Catalog, segment, key| c.cold_segment(segment).unwrap().lookup(key);
        let before: Vec<_> = (keys.clone())
            .map(|key| body(&c, u32::from(key > rows.cast_unsigned()), key).unwrap())
            .collect();
        let read = decode_row_body_dense(&before[0], &schema, 47);
        assert_eq!(
            read.is_ok_and(|(_, used)| used == before[0].len()),
            fits,
            "{table}"
        );
        let report = c.compact_cold_segments(table, "pkey", u64::MAX).unwrap();
        assert_eq!(report.sources, [0, 1], "{table}");
        assert_eq!(&report.merged_segment_bytes[..8], b"SPGSEG\x04\x00");
        let merged = report.merged_segment_id.unwrap();
        assert_eq!(c.cold_segment_ids_global(), [merged], "{table}");
        for (key, bytes) in keys.zip(before) {
            assert_eq!(body(&c, merged, key), Some(bytes), "{table} {key}");
        }
    }
}
