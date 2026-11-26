//! Each element type of an array kept as its elements' text has a tag of
//! its own in the image, which reads back as that type, and a row holding
//! one is stored and read back whole.

use spg_storage::{
    ArrayElem, ColumnSchema, DataType, Plain, Row, TableSchema, Value, decode_row_body_dense,
    encode_row_body_dense,
};

const PLAIN: [Plain; 13] = [
    Plain::Point,
    Plain::Lseg,
    Plain::Path,
    Plain::PgBox,
    Plain::Polygon,
    Plain::Line,
    Plain::Circle,
    Plain::PgLsn,
    Plain::Xid,
    Plain::Cid,
    Plain::Tid,
    Plain::TsVector,
    Plain::TsQuery,
];

#[test]
fn each_tag_names_its_element_type() {
    let mut tags = Vec::new();
    for e in ArrayElem::ALL
        .into_iter()
        .chain(PLAIN.map(ArrayElem::Plain))
    {
        assert_eq!(ArrayElem::from_tag(e.tag()), Some(e), "{e:?}");
        assert_eq!(ArrayElem::of_scalar(e.scalar()), Some(e), "{e:?}");
        tags.push(e.tag());
    }
    tags.sort_unstable();
    tags.dedup();
    assert_eq!(tags.len(), ArrayElem::ALL.len() + PLAIN.len());
}

#[test]
fn a_row_of_each_is_read_back() {
    for p in PLAIN {
        let ty = DataType::ElemArray(ArrayElem::Plain(p));
        let schema = TableSchema::new("t", vec![ColumnSchema::new("a", ty, true)]);
        let v = Value::ElemArray(ArrayElem::Plain(p), vec![Some("x".into()), None]);
        let row = Row { values: vec![v] };
        let bytes = encode_row_body_dense(&row, &schema);
        let (back, _) = decode_row_body_dense(&bytes, &schema, 146).unwrap();
        assert_eq!(back, row, "{p:?}");
    }
}
