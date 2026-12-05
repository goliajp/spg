//! A row in the redo log holds every value the way a column does. The
//! values with no tag of their own outside a column (`inet`, `xml`,
//! `bool[]`, a multirange, the geometric types, …) panicked there, so an
//! embedded database writing one into a table it logs by row stopped.

use spg_storage::row_header::RowId;
use spg_storage::{
    ArrayElem, Point2D, RangeKind, RangeSpan, Row, RowChange, Value, decode_redo_log,
    encode_redo_log,
};

fn values() -> Vec<Value<'static>> {
    let p = |x, y| Point2D { x, y };
    vec![
        Value::BoolArray(vec![Some(true), None]),
        Value::SmallIntArray(vec![Some(2), None]),
        Value::Int2Vector(vec![1, 2]),
        Value::OidVector(vec![23, 25]),
        Value::FloatArray(vec![Some(1.5), None]),
        Value::DateArray(vec![Some(3), None]),
        Value::TimestampArray(vec![Some(4), None]),
        Value::TimestamptzArray(vec![Some(5), None]),
        Value::UuidArray(vec![Some([7; 16]), None]),
        Value::JsonArray(vec![Some("{}".into()), None]),
        Value::JsonbArray(vec![Some("[1]".into()), None]),
        Value::BytesArray(vec![Some(vec![1, 2]), None]),
        Value::VarcharArray(vec![Some("a".into()), None]),
        Value::ElemArray(
            ArrayElem::Macaddr,
            vec![Some("08:00:2b:01:02:03".into()), None],
        ),
        Value::RealArray(vec![Some(0.5), None]),
        Value::TimeArray(vec![Some(6), None]),
        Value::TimeTzArray(vec![Some((7, 3600)), None]),
        Value::InetArray(vec![Some((4, 32, [1; 16])), None]),
        Value::XmlArray(vec![Some("<a/>".into()), None]),
        Value::CharArray(vec![Some("b".into()), None]),
        Value::MoneyArray(vec![Some(100), None]),
        Value::Multirange {
            kind: RangeKind::Int4,
            ranges: vec![RangeSpan {
                lower: Some(Box::new(Value::Int(2))),
                upper: Some(Box::new(Value::Int(3))),
                lower_inc: true,
                upper_inc: false,
                empty: false,
            }],
        },
        Value::Point(p(1.0, 2.0)),
        Value::Lseg(p(0.0, 0.0), p(1.0, 1.0)),
        Value::Path {
            points: vec![p(0.0, 0.0), p(1.0, 2.0)],
            closed: true,
        },
        Value::PgBox(p(2.0, 2.0), p(0.0, 0.0)),
        Value::Polygon(vec![p(0.0, 0.0), p(1.0, 0.0), p(0.0, 1.0)]),
        Value::Line {
            a: 1.0,
            b: -1.0,
            c: 0.0,
        },
        Value::Circle {
            center: p(1.0, 1.0),
            radius: 2.0,
        },
        Value::Inet {
            family: 4,
            bits: 24,
            addr: [10, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        },
        Value::Cidr {
            family: 4,
            bits: 8,
            addr: [10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        },
        Value::Macaddr([8, 0, 0x2b, 1, 2, 3]),
        Value::Macaddr8([8, 0, 0x2b, 1, 2, 3, 4, 5]),
        Value::PgLsn(0x16_B374_D848),
        Value::BitString {
            nbits: 5,
            bytes: vec![0b1010_1000].into(),
        },
        Value::Xml("<doc/>".into()),
        Value::Char1(b'x'),
    ]
}

#[test]
fn every_value_reads_back_from_the_redo_log() {
    for v in values() {
        let change = RowChange::Insert {
            table: String::from("t"),
            row: Row {
                values: vec![Value::Int(1), v.clone()],
            },
            rowid: RowId(9),
            writer_version: 3,
        };
        let back = decode_redo_log(&encode_redo_log(core::slice::from_ref(&change))).unwrap();
        assert_eq!(back, vec![change], "{v:?}");
    }
}

/// A `char(n)` value comes back as `char(n)`, not as text: text compares
/// and concatenates with the trailing blanks.
#[test]
fn a_char_value_reads_back_as_char() {
    let change = RowChange::Insert {
        table: String::from("t"),
        row: Row {
            values: vec![Value::BpChar("a   ".into())],
        },
        rowid: RowId(9),
        writer_version: 3,
    };
    let back = decode_redo_log(&encode_redo_log(core::slice::from_ref(&change))).unwrap();
    let [RowChange::Insert { row, .. }] = back.as_slice() else {
        panic!("{back:?}");
    };
    assert!(
        matches!(&row.values[0], Value::BpChar(s) if s == "a   "),
        "{:?}",
        row.values[0]
    );
}
