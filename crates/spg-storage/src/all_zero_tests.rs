//! MySQL's all-zero dates and timestamps in row bodies, index keys, images
//! and logs, beside the ordinary values whose stored form they must not change.

use super::*;
use alloc::vec;

const ORDINARY_DAY: i32 = 20_000;
const ORDINARY_MICROS: i64 = 1_700_000_000_000_000;

fn schema() -> TableSchema {
    TableSchema::new(
        "t",
        vec![
            ColumnSchema::new("id", DataType::BigInt, false),
            ColumnSchema::new("d", DataType::Date, true),
            ColumnSchema::new("ts", DataType::Timestamp, true),
            ColumnSchema::new("tz", DataType::Timestamptz, true),
            ColumnSchema::new("tail", DataType::Text, true),
        ],
    )
}

fn row(
    id: i64,
    d: Value<'static>,
    ts: Value<'static>,
    tz: Value<'static>,
    tail: &str,
) -> Row<'static> {
    Row::new(vec![
        Value::BigInt(id),
        d,
        ts,
        tz,
        Value::text(tail.to_string()),
    ])
}

fn ordinary(id: i64) -> Row<'static> {
    row(
        id,
        Value::Date(ORDINARY_DAY),
        Value::Timestamp(ORDINARY_MICROS),
        Value::Timestamp(-1),
        "tail",
    )
}

/// Ordinary, all-zero and NULL cells in every combination of the columns.
fn mixed() -> Vec<Row<'static>> {
    let mut rows = Vec::new();
    for d in [Value::Date(ORDINARY_DAY), Value::ZeroDate, Value::Null] {
        for ts in [
            Value::Timestamp(i64::MIN),
            Value::ZeroTimestamp,
            Value::Null,
        ] {
            for tz in [Value::Timestamp(7), Value::ZeroTimestamp, Value::Null] {
                let id = i64::try_from(rows.len()).unwrap();
                rows.push(row(id, d.clone(), ts.clone(), tz, "a tail"));
            }
        }
    }
    rows
}

fn body_at(row: &Row<'_>, version: u8) -> Vec<u8> {
    let mut out = Vec::new();
    encode_row_body_dense_at(row, &schema(), version, &mut out).unwrap();
    out
}

fn bytes(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

#[test]
fn a_current_body_marks_each_temporal_cell() {
    let r = row(
        1,
        Value::ZeroDate,
        Value::Timestamp(5),
        Value::ZeroTimestamp,
        "x",
    );
    let body = encode_row_body_dense(&r, &schema());
    let want = bytes(&[
        &[0],
        &1i64.to_le_bytes(),
        &[1],
        &[0],
        &5i64.to_le_bytes(),
        &[1],
        &[1, 0, b'x'],
    ]);
    assert_eq!(body, want);
    let (back, used) = decode_row_body_dense(&body, &schema(), CURRENT_ROW_CODEC_VERSION).unwrap();
    assert_eq!((back, used), (r, body.len()));
}

#[test]
fn an_older_body_keeps_its_bytes() {
    let want = bytes(&[
        &[0],
        &3i64.to_le_bytes(),
        &ORDINARY_DAY.to_le_bytes(),
        &ORDINARY_MICROS.to_le_bytes(),
        &(-1i64).to_le_bytes(),
        &[4, 0],
        b"tail",
    ]);
    for version in [8, 47, 159] {
        assert_eq!(body_at(&ordinary(3), version), want, "version {version}");
        let (back, used) = decode_row_body_dense(&want, &schema(), version).unwrap();
        assert_eq!((back, used), (ordinary(3), want.len()), "version {version}");
    }
}

#[test]
fn an_older_version_refuses_an_all_zero_value() {
    let range = TableSchema::new(
        "r",
        vec![ColumnSchema::new(
            "r",
            DataType::Range(RangeKind::Date),
            true,
        )],
    );
    let spanning = Row::new(vec![Value::Range {
        kind: RangeKind::Date,
        lower: Some(alloc::boxed::Box::new(Value::ZeroDate)),
        upper: None,
        lower_inc: true,
        upper_inc: false,
        empty: false,
    }]);
    let mut out = vec![9];
    for (schema, r) in [
        (
            schema(),
            row(1, Value::ZeroDate, Value::Null, Value::Null, "x"),
        ),
        (
            schema(),
            row(1, Value::Null, Value::Null, Value::ZeroTimestamp, "x"),
        ),
        (range, spanning),
    ] {
        let refused = encode_row_body_dense_at(&r, &schema, 159, &mut out);
        assert!(
            matches!(refused, Err(StorageError::Unsupported(_))),
            "{refused:?}"
        );
        assert_eq!(out, [9], "nothing is written");
        let mut current = Vec::new();
        encode_row_body_dense_at(&r, &schema, 160, &mut current).unwrap();
        let (back, _) = decode_row_body_dense(&current, &schema, 160).unwrap();
        assert_eq!(back, r);
    }
}

#[test]
fn an_unknown_form_byte_is_corrupt() {
    let mut body = encode_row_body_dense(&ordinary(1), &schema());
    assert_eq!(body[9], 0, "the date's form byte");
    body[9] = 2;
    let read = decode_row_body_dense(&body, &schema(), CURRENT_ROW_CODEC_VERSION);
    assert!(
        matches!(&read, Err(StorageError::Corrupt(m)) if m.contains("form byte 2")),
        "{read:?}"
    );
}

#[test]
fn encoded_lengths_and_pruned_decodes_agree_with_the_encoder() {
    let schema = schema();
    let mut batch = Vec::new();
    for r in mixed() {
        let body = encode_row_body_dense(&r, &schema);
        assert_eq!(body.len(), row_body_encoded_len(&r, &schema), "{r:?}");
        batch.extend_from_slice(&body);
    }
    let needed = [true, false, true, false, false];
    let (mut at, mut masked) = (0, Vec::new());
    for r in mixed() {
        let (back, used) =
            decode_row_body_dense_pruned(&batch[at..], &schema, CURRENT_ROW_CODEC_VERSION, &needed)
                .unwrap();
        at += used;
        assert_eq!(
            (&back.values[0], &back.values[2]),
            (&r.values[0], &r.values[2])
        );
        assert_eq!(back.values[4], Value::Null, "the unread text is skipped");
        encode_row_body_dense_masked_into(&r, &schema, &needed, &mut masked);
    }
    assert_eq!(at, batch.len());
    at = 0;
    for r in mixed() {
        let (back, used) =
            decode_row_body_dense(&masked[at..], &schema, CURRENT_ROW_CODEC_VERSION).unwrap();
        at += used;
        assert_eq!(back.values[2], r.values[2]);
        assert_eq!(back.values[1], Value::Null);
    }
    assert_eq!(at, masked.len());
}

fn indexed() -> Catalog {
    let mut c = Catalog::new();
    c.create_table(schema()).unwrap();
    let t = c.get_mut("t").unwrap();
    t.add_index("by_d".into(), "d").unwrap();
    t.add_index("by_tz".into(), "tz").unwrap();
    t.add_index("uniq_ts".into(), "ts").unwrap();
    t.indices_mut()[2].is_unique = true;
    t.add_multi_index("by_d_id", 1, vec![0]).unwrap();
    t.insert(ordinary(1)).unwrap();
    t.insert(row(
        2,
        Value::ZeroDate,
        Value::ZeroTimestamp,
        Value::ZeroTimestamp,
        "two",
    ))
    .unwrap();
    t.insert(row(3, Value::Null, Value::Null, Value::Null, "three"))
        .unwrap();
    t.insert(row(
        4,
        Value::ZeroDate,
        Value::Timestamp(4),
        Value::ZeroTimestamp,
        "four",
    ))
    .unwrap();
    c
}

fn entries(t: &Table, name: &str) -> Vec<(Vec<IndexKey>, Vec<RowLocator>)> {
    let idx = t.indices().iter().find(|i| i.name == name).unwrap();
    match &idx.kind {
        IndexKind::BTree(m) => m
            .iter()
            .map(|(k, l)| (vec![k.clone()], l.iter().copied().collect()))
            .collect(),
        IndexKind::BTreeMulti(m) => m
            .iter()
            .map(|(k, l)| (k.to_vec(), l.iter().copied().collect()))
            .collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn zero_keys_survive_a_reopen_as_the_keys_a_rebuild_makes() {
    let cat = indexed();
    let back = Catalog::deserialize(&cat.serialize()).unwrap();
    let (was, t) = (cat.get("t").unwrap(), back.get("t").unwrap());
    assert!(t.rows().iter().eq(was.rows().iter()));
    let mut rebuilt = Catalog::new();
    rebuilt.create_table(schema()).unwrap();
    let fresh = rebuilt.get_mut("t").unwrap();
    for r in t.rows() {
        fresh.insert(r.clone()).unwrap();
    }
    for (name, column) in [("by_d", "d"), ("by_tz", "tz"), ("uniq_ts", "ts")] {
        fresh.add_index(name.into(), column).unwrap();
    }
    fresh.add_multi_index("by_d_id", 1, vec![0]).unwrap();
    for name in ["by_d", "by_tz", "uniq_ts", "by_d_id"] {
        assert_eq!(entries(t, name), entries(was, name), "{name} reopened");
        assert_eq!(entries(t, name), entries(fresh, name), "{name} rebuilt");
    }
    let hot = |i: usize| RowLocator::Hot(i);
    let find = |name: &str| t.indices().iter().find(|i| i.name == name).unwrap();
    assert_eq!(
        find("by_d").lookup_eq(&IndexKey::ZeroDate),
        &[hot(1), hot(3)]
    );
    assert_eq!(
        find("by_tz").lookup_eq(&IndexKey::ZeroTimestamp),
        &[hot(1), hot(3)]
    );
    assert!(find("uniq_ts").is_unique);
    assert_eq!(
        find("uniq_ts").lookup_eq(&IndexKey::ZeroTimestamp),
        &[hot(1)]
    );
    let pair = [IndexKey::ZeroDate, IndexKey::Int(4)];
    assert_eq!(find("by_d_id").lookup_eq_multi(&pair), &[hot(3)]);
}

#[test]
fn an_older_image_still_writes_and_reads_ordinary_rows() {
    let mut cat = Catalog::new();
    let mut s = schema();
    s.columns[1].default = Some(Value::Date(5));
    cat.create_table(s).unwrap();
    let t = cat.get_mut("t").unwrap();
    t.add_index("by_d".into(), "d").unwrap();
    t.insert(ordinary(1)).unwrap();
    let image = cat.serialize_at(159);
    let body = body_at(&ordinary(1), 159);
    assert!(image.windows(body.len()).any(|w| w == body.as_slice()));
    let back = Catalog::deserialize(&image).unwrap();
    let t = back.get("t").unwrap();
    assert_eq!(t.rows().get(0), Some(&ordinary(1)));
    assert_eq!(t.schema().columns[1].default, Some(Value::Date(5)));
    let key = IndexKey::Int(i64::from(ORDINARY_DAY));
    assert_eq!(t.indices()[0].lookup_eq(&key), &[RowLocator::Hot(0)]);
}

#[test]
#[should_panic(expected = "a row the version can store")]
fn an_older_image_of_an_all_zero_row_is_refused() {
    let _ = indexed().serialize_at(159);
}

fn with_zero_default() -> Catalog {
    let mut cat = Catalog::new();
    let mut s = schema();
    s.columns[1].default = Some(Value::ZeroDate);
    cat.create_table(s).unwrap();
    cat
}

#[test]
fn an_all_zero_default_survives_a_reopen() {
    let back = Catalog::deserialize(&with_zero_default().serialize()).unwrap();
    let default = &back.get("t").unwrap().schema().columns[1].default;
    assert_eq!(*default, Some(Value::ZeroDate));
}

#[test]
#[should_panic(expected = "a default the version can store")]
fn an_older_image_of_an_all_zero_default_is_refused() {
    let _ = with_zero_default().serialize_at(159);
}

#[test]
fn logs_carry_all_zero_payloads_and_keys_from_their_version_on() {
    let zero = vec![Value::ZeroDate, Value::ZeroTimestamp, Value::Null];
    let plain = vec![Value::Date(1), Value::Timestamp(2), Value::Null];
    let tables = vec![keyed_redo::TableChanges {
        table: "t".into(),
        columns: vec!["d".into(), "ts".into(), "n".into()],
        key: vec![0, 1],
        changes: vec![
            keyed_redo::KeyedChange::Insert { row: zero.clone() },
            keyed_redo::KeyedChange::Update {
                key: zero[..2].to_vec(),
                row: plain.clone(),
            },
            keyed_redo::KeyedChange::Delete {
                key: zero[..2].to_vec(),
            },
        ],
    }];
    let mut log = keyed_redo::encode_keyed_changes(&tables);
    assert_eq!(keyed_redo::decode_keyed_changes(&log).unwrap(), tables);
    log[1] = 159;
    assert!(
        keyed_redo::decode_keyed_changes(&log).is_err(),
        "159 has no such tag"
    );

    for v in [Value::ZeroDate, Value::ZeroTimestamp] {
        let mut named = keyed_redo::encode_named_values(&[("v", &v)]);
        let back = keyed_redo::decode_named_values(&named).unwrap();
        assert_eq!(back, [("v".to_string(), v.clone())]);
        named[0] = 159;
        let refused = keyed_redo::decode_named_values(&named);
        assert!(refused.is_err(), "{v:?} read as {refused:?}");
    }

    let changes = vec![
        RowChange::Insert {
            table: "t".into(),
            row: Row::new(zero.clone()),
            rowid: row_header::RowId(1),
            writer_version: 0,
        },
        RowChange::Update {
            table: "t".into(),
            pos: 0,
            new_row: zero,
            rowid: row_header::RowId(2),
            writer_version: 0,
        },
    ];
    let mut log = encode_redo_log(&changes);
    assert_eq!(decode_redo_log(&log).unwrap(), changes);
    log[2] = 159;
    assert!(decode_redo_log(&log).is_err());
}

#[test]
fn a_range_summary_reaches_down_to_an_all_zero_value() {
    let mut cat = Catalog::new();
    cat.create_table(schema()).unwrap();
    let t = cat.get_mut("t").unwrap();
    t.insert(ordinary(1)).unwrap();
    t.insert(row(
        2,
        Value::ZeroDate,
        Value::ZeroTimestamp,
        Value::Null,
        "two",
    ))
    .unwrap();
    t.add_brin_index("built".into(), "d").unwrap();
    t.add_brin_index("also".into(), "ts").unwrap();
    let before = |t: &Table, c, day| t.brin_candidate_slots(c, None, Some(day)).unwrap();
    let two = core::iter::once(0..2).collect::<Vec<_>>();
    assert_eq!(before(t, 1, -5), two);
    assert_eq!(before(t, 2, -5), two);
    // and one an insert widened rather than the build
    let mut cat = Catalog::new();
    cat.create_table(schema()).unwrap();
    let t = cat.get_mut("t").unwrap();
    t.add_brin_index("widened".into(), "d").unwrap();
    t.insert(ordinary(1)).unwrap();
    assert_eq!(before(t, 1, -5), []);
    t.insert(row(2, Value::ZeroDate, Value::Null, Value::Null, "two"))
        .unwrap();
    assert_eq!(before(t, 1, -5), two);
}
