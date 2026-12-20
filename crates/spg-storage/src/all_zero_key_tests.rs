//! The index keys of all-zero dates and timestamps: their stored form, and
//! their place among the keys there were before them.

use super::*;
use alloc::vec;

#[test]
fn index_keys_keep_their_bytes_and_the_zero_ones_have_their_own() {
    for n in [i64::MIN, i64::from(i32::MIN), -1, 0, i64::MAX] {
        for version in [9, 159, FILE_VERSION] {
            let mut out = Vec::new();
            write_index_key(&mut out, &IndexKey::Int(n), version);
            assert_eq!(out, [&[0][..], &n.to_le_bytes()].concat());
        }
    }
    for (key, tag) in [(IndexKey::ZeroDate, 7), (IndexKey::ZeroTimestamp, 8)] {
        let mut out = Vec::new();
        write_index_key(&mut out, &key, FILE_VERSION);
        assert_eq!(out, [tag]);
        let read = |v| Cursor::new(&out).with_codec_version(v).read_index_key();
        assert_eq!(read(FILE_VERSION).unwrap(), key);
        assert!(matches!(read(159), Err(StorageError::Corrupt(_))));
    }
}

/// The key as it was before the all-zero ones, ordered by its declaration.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum EarlierKey {
    Int(i64),
    Text(String),
    Bool(bool),
    Uuid([u8; 16]),
    Bytes(Vec<u8>),
    Numeric(alloc::boxed::Box<NumericKey>),
    Null,
}

fn earlier(k: &IndexKey) -> EarlierKey {
    match k.clone() {
        IndexKey::Int(n) => EarlierKey::Int(n),
        IndexKey::Text(s) => EarlierKey::Text(s),
        IndexKey::Bool(b) => EarlierKey::Bool(b),
        IndexKey::Uuid(u) => EarlierKey::Uuid(u),
        IndexKey::Bytes(b) => EarlierKey::Bytes(b),
        IndexKey::Numeric(n) => EarlierKey::Numeric(n),
        IndexKey::Null => EarlierKey::Null,
        k => unreachable!("{k:?} is new"),
    }
}

#[test]
fn zero_keys_order_among_the_integers_and_move_no_other_key() {
    let numeric = |n| IndexKey::Numeric(alloc::boxed::Box::new(NumericKey::from_i128(n)));
    let day = i64::from(i32::MIN);
    let ascending = [
        IndexKey::Int(i64::MIN),
        IndexKey::ZeroTimestamp,
        IndexKey::Int(i64::MIN + 1),
        IndexKey::Int(day),
        IndexKey::ZeroDate,
        IndexKey::Int(day + 1),
        IndexKey::Int(0),
        IndexKey::Int(i64::MAX),
        IndexKey::Text(String::new()),
        IndexKey::Text("b".into()),
        IndexKey::Bool(false),
        IndexKey::Bool(true),
        IndexKey::Uuid([0; 16]),
        IndexKey::Uuid([7; 16]),
        IndexKey::Bytes(vec![]),
        IndexKey::Bytes(vec![1]),
        numeric(-1),
        numeric(1),
        IndexKey::Null,
    ];
    let new = |k: &IndexKey| matches!(k, IndexKey::ZeroDate | IndexKey::ZeroTimestamp);
    for (i, a) in ascending.iter().enumerate() {
        for (j, b) in ascending.iter().enumerate() {
            assert_eq!(a.cmp(b), i.cmp(&j), "{a:?} against {b:?}");
            assert_eq!(a == b, i == j);
            if !new(a) && !new(b) {
                assert_eq!(a.cmp(b), earlier(a).cmp(&earlier(b)), "{a:?} against {b:?}");
            }
        }
    }
    assert_eq!(size_of::<IndexKey>(), size_of::<EarlierKey>());
}

#[test]
fn a_probe_takes_the_key_of_the_column_it_probes() {
    let key = |v: &Value<'_>, ty| IndexKey::from_value_for_column(v, ty);
    for v in [Value::ZeroDate, Value::ZeroTimestamp] {
        assert_eq!(key(&v, DataType::Date), Some(IndexKey::ZeroDate));
        assert_eq!(key(&v, DataType::Timestamp), Some(IndexKey::ZeroTimestamp));
        assert_eq!(
            key(&v, DataType::Timestamptz),
            Some(IndexKey::ZeroTimestamp)
        );
        assert_eq!(key(&v, DataType::BigInt), None);
    }
}

#[test]
fn a_range_from_an_all_zero_bound_keys_between_minus_infinity_and_every_day() {
    let key = |lower, lower_inc| {
        range_excl_index_key(&Value::Range {
            kind: RangeKind::Date,
            lower: Some(alloc::boxed::Box::new(lower)),
            upper: None,
            lower_inc,
            upper_inc: false,
            empty: false,
        })
        .unwrap()
    };
    let ascending = [
        key(Value::Date(i32::MIN), true),
        key(Value::Date(i32::MIN), false),
        key(Value::ZeroDate, true),
        key(Value::ZeroDate, false),
        key(Value::Date(i32::MIN + 1), true),
    ];
    assert!(ascending.windows(2).all(|w| w[0] < w[1]), "{ascending:?}");
    assert!(key(Value::Timestamp(i64::MIN), false) < key(Value::ZeroTimestamp, true));
    assert!(key(Value::ZeroTimestamp, false) < key(Value::Timestamp(i64::MIN + 1), true));
}

#[test]
#[should_panic(expected = "ZeroDate in version 159")]
fn an_older_image_of_an_all_zero_key_is_refused() {
    write_index_key(&mut Vec::new(), &IndexKey::ZeroDate, 159);
}
