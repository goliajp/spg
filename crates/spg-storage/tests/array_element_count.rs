//! An array, a tsvector or a multirange of 65535 elements or more is
//! stored and read back whole; its count no longer fits the u16 a row body
//! held it in, and writing one panicked (a CHECKPOINT of a table holding
//! one killed the server).

use spg_storage::{
    ColumnSchema, DataType, IntervalKind, IntervalSpan, NumericCell, RangeKind, RangeSpan, Row,
    TableSchema, TsLexeme, TsPos, Value, decode_row_body_dense, encode_row_body_dense,
    row_body_encoded_len,
};

const CODEC_VERSION: u8 = 134;

fn arrays(n: usize) -> Vec<(DataType, Value<'static>)> {
    let nth = |i: usize| (i % 7 != 3).then_some(i);
    vec![
        (
            DataType::IntArray,
            Value::IntArray((0..n).map(|i| nth(i).map(|i| i as i32)).collect()),
        ),
        (
            DataType::BigIntArray,
            Value::BigIntArray((0..n).map(|i| nth(i).map(|i| i as i64)).collect()),
        ),
        (
            DataType::TextArray,
            Value::TextArray((0..n).map(|i| nth(i).map(|i| i.to_string())).collect()),
        ),
        (
            DataType::BoolArray,
            Value::BoolArray((0..n).map(|i| nth(i).map(|i| i % 2 == 0)).collect()),
        ),
        (
            DataType::FloatArray,
            Value::FloatArray((0..n).map(|i| nth(i).map(|i| i as f64 / 2.0)).collect()),
        ),
        (
            DataType::BytesArray,
            Value::BytesArray((0..n).map(|i| nth(i).map(|i| vec![i as u8])).collect()),
        ),
        (
            DataType::SmallIntArray,
            Value::SmallIntArray((0..n).map(|i| nth(i).map(|i| i as i16)).collect()),
        ),
        (
            DataType::DateArray,
            Value::DateArray((0..n).map(|i| nth(i).map(|i| i as i32)).collect()),
        ),
        (
            DataType::TimestampArray,
            Value::TimestampArray((0..n).map(|i| nth(i).map(|i| i as i64)).collect()),
        ),
        (
            DataType::TimestamptzArray,
            Value::TimestamptzArray((0..n).map(|i| nth(i).map(|i| i as i64)).collect()),
        ),
        (
            DataType::RealArray,
            Value::RealArray((0..n).map(|i| nth(i).map(|i| i as f32)).collect()),
        ),
        (
            DataType::TimeArray,
            Value::TimeArray((0..n).map(|i| nth(i).map(|i| i as i64)).collect()),
        ),
        (
            DataType::TimeTzArray,
            Value::TimeTzArray((0..n).map(|i| nth(i).map(|i| (i as i64, 3600))).collect()),
        ),
        (
            DataType::UuidArray,
            Value::UuidArray((0..n).map(|i| nth(i).map(|i| [i as u8; 16])).collect()),
        ),
        (
            DataType::InetArray,
            Value::InetArray(
                (0..n)
                    .map(|i| nth(i).map(|i| (4, 32, [i as u8; 16])))
                    .collect(),
            ),
        ),
        (
            DataType::MoneyArray,
            Value::MoneyArray((0..n).map(|i| nth(i).map(|i| i as i64)).collect()),
        ),
        (
            DataType::VarcharArray,
            Value::VarcharArray((0..n).map(|i| nth(i).map(|i| i.to_string())).collect()),
        ),
        (
            DataType::JsonbArray,
            Value::JsonbArray((0..n).map(|i| nth(i).map(|i| i.to_string())).collect()),
        ),
        (
            DataType::NumericArray,
            Value::NumericArray(
                (0..n)
                    .map(|i| {
                        nth(i).map(|i| NumericCell::Finite {
                            scaled: i as i128,
                            scale: 2,
                        })
                    })
                    .collect(),
            ),
        ),
        (
            DataType::IntervalArray,
            Value::IntervalArray(
                (0..n)
                    .map(|i| {
                        nth(i).map(|i| IntervalSpan {
                            months: 0,
                            days: i as i32,
                            micros: 0,
                            kind: IntervalKind::Finite,
                        })
                    })
                    .collect(),
            ),
        ),
    ]
}

/// The other bodies counted the same way, with the length of the marker
/// that says a u32 count follows.
fn others(n: usize) -> Vec<(DataType, Value<'static>, usize)> {
    let lexemes = (0..n)
        .map(|i| TsLexeme {
            word: format!("w{i:06}"),
            positions: vec![TsPos {
                pos: (i % 100) as u16 + 1,
                weight: (i % 4) as u8,
            }],
        })
        .collect();
    let ranges = (0..n)
        .map(|i| RangeSpan {
            lower: Some(Box::new(Value::Int(2 * i as i32))),
            upper: Some(Box::new(Value::Int(2 * i as i32 + 1))),
            lower_inc: true,
            upper_inc: false,
            empty: false,
        })
        .collect();
    let mut all: Vec<_> = arrays(n).into_iter().map(|(t, v)| (t, v, 1)).collect();
    all.push((DataType::TsVector, Value::TsVector(lexemes), 6));
    all.push((
        DataType::Multirange(RangeKind::Int4),
        Value::Multirange {
            kind: RangeKind::Int4,
            ranges,
        },
        1,
    ));
    all
}

fn schema(ty: DataType) -> TableSchema {
    TableSchema::new("t", vec![ColumnSchema::new("a", ty, true)])
}

#[test]
fn a_long_array_is_stored_whole() {
    for n in [0, 3, 65_534, 65_535, 70_000] {
        for (ty, v, _) in others(n) {
            let schema = schema(ty);
            let row = Row { values: vec![v] };
            let bytes = encode_row_body_dense(&row, &schema);
            // a multirange's length is an estimate
            if !matches!(ty, DataType::Multirange(_)) {
                assert_eq!(
                    bytes.len(),
                    row_body_encoded_len(&row, &schema),
                    "{ty:?} {n}"
                );
            }
            let (back, used) = decode_row_body_dense(&bytes, &schema, CODEC_VERSION).unwrap();
            assert_eq!(used, bytes.len(), "{ty:?} {n}");
            assert_eq!(back, row, "{ty:?} {n}");
        }
    }
}

/// An earlier release wrote an array of exactly 65535 elements with a plain
/// u16 count; it reads back as it was.
#[test]
fn an_older_array_of_65535_elements_still_reads() {
    for (ty, v, marker) in others(65_535) {
        // a tsvector is now marked whatever its count; its older forms are
        // read in tsvector_position_weights
        if ty == DataType::TsVector {
            continue;
        }
        let schema = schema(ty);
        let row = Row { values: vec![v] };
        let bytes = encode_row_body_dense(&row, &schema);
        let (marked, rest) = (2 + marker, 2 + marker + 4);
        let at = bytes
            .windows(rest)
            .position(|w| w[..2] == [0xFF, 0xFF] && w[marked..] == [0xFF, 0xFF, 0, 0])
            .expect("the extended count");
        let mut older = bytes[..at + 2].to_vec();
        older.extend_from_slice(&bytes[at + rest..]);
        let (back, _) = decode_row_body_dense(&older, &schema, CODEC_VERSION).unwrap();
        assert_eq!(back, row, "{ty:?}");
    }
}
