//! A partition role survives the round trip: tag 5 is a HASH child placed
//! by FNV-1a before 9.2, tag 7 one placed by PostgreSQL's hash; tag 2 a
//! RANGE child before FILE_VERSION 137 (one key column), tag 8 after it.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Cursor, read_partition_role, write_partition_role};
use crate::{
    Catalog, ColumnSchema, DataType, FILE_VERSION, PartitionBound, PartitionKind, PartitionRole,
    TableSchema,
};

fn hash_child(pg_placed: bool) -> PartitionRole {
    PartitionRole::Hash {
        parent_name: String::from("p"),
        modulus: 3,
        remainder: 1,
        pg_placed,
    }
}

fn range_child(lower: Vec<PartitionBound>, upper: Vec<PartitionBound>) -> PartitionRole {
    PartitionRole::Range {
        parent_name: String::from("p"),
        lower,
        upper,
    }
}

fn round_trip(role: &PartitionRole, version: u8) -> (u8, Option<PartitionRole>) {
    let mut out = Vec::new();
    write_partition_role(&mut out, Some(role), version);
    let mut cur = Cursor::new(&out);
    // a value inside reads as the file it is in was written
    cur.codec_version = FILE_VERSION;
    let back = read_partition_role(&mut cur).unwrap();
    assert_eq!(cur.pos, out.len(), "the role is read to its last byte");
    (out[0], back)
}

#[test]
fn a_hash_childs_placement_round_trips_under_its_own_tag() {
    for (pg_placed, tag) in [(false, 5u8), (true, 7)] {
        assert_eq!(
            round_trip(&hash_child(pg_placed), FILE_VERSION),
            (tag, Some(hash_child(pg_placed)))
        );
    }
}

/// The bytes a FILE_VERSION 136 writer produced for `FROM (5) TO (MAXVALUE)`
/// read back as one-element lists.
#[test]
fn a_single_column_range_child_written_before_137_reads_as_one_bound_each() {
    let mut old = vec![2u8, 1, 0, b'p', 4];
    old.extend_from_slice(&5i32.to_le_bytes());
    old.push(1);
    let back = read_partition_role(&mut Cursor::new(&old)).unwrap();
    let want = range_child(vec![PartitionBound::Int(5)], vec![PartitionBound::MaxValue]);
    assert_eq!(back, Some(want.clone()));
    // and a 136 writer still writes them that way
    let mut again = Vec::new();
    write_partition_role(&mut again, Some(&want), 136);
    assert_eq!(again, old);
}

#[test]
fn a_multi_column_range_child_round_trips_under_tag_8() {
    let role = range_child(
        vec![
            PartitionBound::Int(1),
            PartitionBound::Text(String::from("a'b")),
            PartitionBound::MinValue,
        ],
        vec![
            PartitionBound::Date(-3),
            PartitionBound::TimestampTz(86_400_000_000),
            PartitionBound::MaxValue,
        ],
    );
    assert_eq!(round_trip(&role, FILE_VERSION), (8, Some(role)));
}

/// A whole catalog image with a two-column RANGE child loads with its
/// bounds, and the same tree written as FILE_VERSION 136 with one key
/// column loads as it did.
#[test]
fn a_catalog_keeps_every_key_columns_bounds_across_versions() {
    let cols = || {
        vec![
            ColumnSchema::new("a", DataType::Int, true),
            ColumnSchema::new("b", DataType::Text, true),
        ]
    };
    let image = |keys: Vec<usize>, child: PartitionRole, version: u8| {
        let mut cat = Catalog::new();
        let mut parent = TableSchema::new("p", cols());
        parent.partition_role = Some(PartitionRole::Parent {
            kind: PartitionKind::Range,
            key_column_positions: keys,
            index_template_sources: Vec::new(),
        });
        cat.create_table(parent).unwrap();
        let mut c = TableSchema::new("p1", cols());
        c.partition_role = Some(child);
        cat.create_table(c).unwrap();
        let back = Catalog::deserialize(&cat.serialize_at(version)).unwrap();
        back.get("p1").unwrap().schema().partition_role.clone()
    };
    let two = range_child(
        vec![
            PartitionBound::Int(1),
            PartitionBound::Text(String::from("m")),
        ],
        vec![PartitionBound::Int(2), PartitionBound::MinValue],
    );
    assert_eq!(image(vec![0, 1], two.clone(), FILE_VERSION), Some(two));
    let one = range_child(vec![PartitionBound::Int(1)], vec![PartitionBound::Int(9)]);
    assert_eq!(image(vec![0], one.clone(), 136), Some(one));
}

/// A bound held as a value (numeric, uuid, boolean, float, char) keeps its
/// type and its exact value through the round trip.
#[test]
fn a_value_held_bound_round_trips() {
    use crate::Value;
    let numeric = Value::Numeric {
        scaled: 1050,
        scale: 2,
        kind: crate::NumericKind::Finite,
    };
    let role = range_child(
        vec![
            PartitionBound::Value(numeric),
            PartitionBound::Value(Value::Bool(true)),
            PartitionBound::MinValue,
        ],
        vec![
            PartitionBound::Value(Value::Uuid([7; 16])),
            PartitionBound::Value(Value::Float(0.5)),
            PartitionBound::Value(Value::Text("ab ".into())),
        ],
    );
    let (_, back) = round_trip(&role, FILE_VERSION);
    assert_eq!(back, Some(role));
}
