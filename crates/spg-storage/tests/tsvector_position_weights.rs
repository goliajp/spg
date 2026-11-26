//! A tsvector keeps a weight for each position, as PostgreSQL does; one
//! written before that kept a single weight per lexeme, which on reading
//! becomes the weight of each of its positions.

use spg_storage::{
    ColumnSchema, DataType, Row, TableSchema, TsLexeme, TsPos, Value, decode_row_body_dense,
    encode_row_body_dense, row_body_encoded_len,
};

const CODEC_VERSION: u8 = 144;

fn schema() -> TableSchema {
    TableSchema::new("t", vec![ColumnSchema::new("v", DataType::TsVector, true)])
}

fn lexeme(word: &str, positions: &[(u16, u8)]) -> TsLexeme {
    TsLexeme {
        word: word.into(),
        positions: (positions.iter())
            .map(|&(pos, weight)| TsPos { pos, weight })
            .collect(),
    }
}

/// The older form: a count, then per lexeme its word, its positions and one weight byte.
fn older(count: &[u8], lexemes: &[(&str, &[u16], u8)]) -> Vec<u8> {
    let mut out = count.to_vec();
    for (word, positions, weight) in lexemes {
        out.extend_from_slice(&(word.len() as u16).to_le_bytes());
        out.extend_from_slice(word.as_bytes());
        out.extend_from_slice(&(positions.len() as u16).to_le_bytes());
        for p in *positions {
            out.extend_from_slice(&p.to_le_bytes());
        }
        out.push(*weight);
    }
    out
}

fn read(body: &[u8]) -> Value<'static> {
    // a row body of one nullable column starts with its null bitmap
    let mut bytes = vec![0u8];
    bytes.extend_from_slice(body);
    let (row, used) = decode_row_body_dense(&bytes, &schema(), CODEC_VERSION).unwrap();
    assert_eq!(used, bytes.len());
    row.values.into_iter().next().unwrap()
}

#[test]
fn each_position_keeps_its_weight() {
    let v = Value::TsVector(vec![
        lexeme("a", &[(1, 3), (3, 0), (16383, 2)]),
        lexeme("b", &[(2, 1)]),
        lexeme("c", &[]),
    ]);
    let row = Row { values: vec![v] };
    let bytes = encode_row_body_dense(&row, &schema());
    assert_eq!(bytes.len(), row_body_encoded_len(&row, &schema()));
    let (back, _) = decode_row_body_dense(&bytes, &schema(), CODEC_VERSION).unwrap();
    assert_eq!(back, row);
}

#[test]
fn an_older_lexeme_weight_is_each_of_its_positions() {
    let want = Value::TsVector(vec![lexeme("a", &[(1, 3), (3, 3)]), lexeme("b", &[(2, 0)])]);
    let lexemes: &[(&str, &[u16], u8)] = &[("a", &[1, 3], 3), ("b", &[2], 0)];
    assert_eq!(read(&older(&2u16.to_le_bytes(), lexemes)), want);
    // and one whose count was written past a u16's marker
    let mut count = vec![0xFF, 0xFF];
    count.extend_from_slice(&[0xFF; 6]);
    count.extend_from_slice(&2u32.to_le_bytes());
    assert_eq!(read(&older(&count, lexemes)), want);
}
