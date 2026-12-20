//! A row keyed by an all-zero date is inserted, updated and deleted by row
//! changes, through the key's index and again after a reopen.

use spg_engine::{Engine, IMPLICIT_TX};
use spg_storage::keyed_redo::{
    KeyedChange, TableChanges, decode_keyed_changes, encode_keyed_changes,
};
use spg_storage::{Catalog, IndexKey, Value};

fn apply(e: &mut Engine, change: KeyedChange) {
    let changes = [TableChanges {
        table: "t".into(),
        columns: ["d", "at", "note"].map(String::from).to_vec(),
        key: vec![0],
        changes: vec![change],
    }];
    let logged = decode_keyed_changes(&encode_keyed_changes(&changes)).expect("reads back");
    e.replay_row_changes(None, &logged).expect("replays");
}

fn row(d: Value<'static>, at: Value<'static>, note: &str) -> Vec<Value<'static>> {
    vec![d, at, Value::Text(note.to_string().into())]
}

/// The notes of the live rows `d`'s index names for `key`.
fn notes(catalog: &Catalog, key: &IndexKey) -> Vec<String> {
    let t = catalog.get("t").unwrap();
    let idx = t.indices().iter().find(|i| i.column_position == 0).unwrap();
    let live = idx.lookup_eq(key).iter().filter_map(|loc| match *loc {
        spg_storage::RowLocator::Hot(i) if !t.headers().get(i).unwrap().is_deleted() => {
            Some(t.rows().get(i).unwrap())
        }
        _ => None,
    });
    live.map(|r| match &r.values[2] {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    })
    .collect()
}

#[test]
fn a_row_keyed_by_a_zero_date_is_updated_and_deleted_by_its_key() {
    let mut e = Engine::new();
    let ddl = "CREATE TABLE t (d date PRIMARY KEY, at timestamp, note text)";
    e.execute_in(ddl, IMPLICIT_TX).unwrap();
    let insert = |row| KeyedChange::Insert { row };
    apply(
        &mut e,
        insert(row(Value::ZeroDate, Value::ZeroTimestamp, "zero")),
    );
    // the date whose integer is the first one, next to the zero date's place
    apply(
        &mut e,
        insert(row(Value::Date(i32::MIN), Value::Null, "first")),
    );
    apply(
        &mut e,
        KeyedChange::Update {
            key: vec![Value::ZeroDate],
            row: row(Value::ZeroDate, Value::Timestamp(1), "changed"),
        },
    );
    let first = IndexKey::Int(i64::from(i32::MIN));
    assert_eq!(notes(e.catalog(), &IndexKey::ZeroDate), ["changed"]);
    assert_eq!(notes(e.catalog(), &first), ["first"]);
    let reopened = Catalog::deserialize(&e.catalog().serialize()).unwrap();
    assert_eq!(notes(&reopened, &IndexKey::ZeroDate), ["changed"]);

    let key = vec![Value::ZeroDate];
    apply(&mut e, KeyedChange::Delete { key });
    assert_eq!(notes(e.catalog(), &IndexKey::ZeroDate), [""; 0]);
    assert_eq!(notes(e.catalog(), &first), ["first"]);
}
