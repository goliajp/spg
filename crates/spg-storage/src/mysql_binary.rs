//! MySQL's `BINARY(n)` and `VARBINARY(n)`: byte strings of at most `n`
//! bytes, a `BINARY` padded with zero bytes to exactly `n`. Stored as bytes
//! like a BLOB, the declaration kept beside the column in a table's image
//! appendix (FILE_VERSION 139+): `[u16 count]([u16 col_pos][u32 n][u8
//! fixed]) × count`. An older image has none.

use alloc::format;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_u16, write_u32};
use crate::{ColumnSchema, StorageError};

/// A `BINARY(len)` (`fixed`) or `VARBINARY(len)` column's declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MysqlBinary {
    pub len: u32,
    pub fixed: bool,
}

impl MysqlBinary {
    /// The type as MySQL spells it: `binary(4)`, `varbinary(4)`.
    #[must_use]
    pub fn type_name(self) -> alloc::string::String {
        let word = if self.fixed { "binary" } else { "varbinary" };
        format!("{word}({})", self.len)
    }
}

pub(crate) fn write(columns: &[ColumnSchema], out: &mut Vec<u8>) {
    let declared: Vec<(usize, MysqlBinary)> = columns
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.mysql_binary.map(|b| (i, b)))
        .collect();
    write_u16(
        out,
        u16::try_from(declared.len()).expect("≤ 65k columns/table"),
    );
    for (pos, b) in declared {
        write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
        write_u32(out, b.len);
        out.push(u8::from(b.fixed));
    }
}

pub(crate) fn read(
    cur: &mut Cursor<'_>,
    columns: &mut [ColumnSchema],
    table_name: &str,
) -> Result<(), StorageError> {
    for _ in 0..cur.read_u16()? {
        let pos = cur.read_u16()? as usize;
        let len = cur.read_u32()?;
        let fixed = cur.read_u8()?;
        match columns.get_mut(pos) {
            Some(col) if fixed <= 1 => {
                col.mysql_binary = Some(MysqlBinary {
                    len,
                    fixed: fixed == 1,
                });
            }
            _ => {
                return Err(StorageError::Corrupt(format!(
                    "binary length appendix: column {pos} for table {table_name:?}"
                )));
            }
        }
    }
    Ok(())
}

/// Each `BINARY(n)` value shorter than `n` bytes, padded with zero bytes to
/// `n`, as MySQL stores it: `'ab'` in a `BINARY(4)` reads back `ab\0\0`.
pub(crate) fn pad(columns: &[ColumnSchema], values: &mut [crate::Value<'static>]) {
    for (col, v) in columns.iter().zip(values.iter_mut()) {
        if let (Some(MysqlBinary { len, fixed: true }), crate::Value::Bytes(b)) =
            (col.mysql_binary, &mut *v)
            && b.len() < len as usize
        {
            b.to_mut().resize(len as usize, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MysqlBinary;
    use crate::{Catalog, ColumnSchema, DataType, TableSchema};

    #[test]
    fn a_binary_length_survives_the_image() {
        let mut b = ColumnSchema::new("b", DataType::Bytes, true);
        b.mysql_binary = Some(MysqlBinary {
            len: 4,
            fixed: true,
        });
        let mut v = ColumnSchema::new("v", DataType::Bytes, true);
        v.mysql_binary = Some(MysqlBinary {
            len: 16,
            fixed: false,
        });
        let blob = ColumnSchema::new("c", DataType::Bytes, true);
        let mut cat = Catalog::new();
        cat.create_table(TableSchema::new("t", alloc::vec![b, v, blob]))
            .unwrap();
        let back = Catalog::deserialize(&cat.serialize()).expect("deserialize");
        let cols = &back.get("t").unwrap().schema().columns;
        let declared: alloc::vec::Vec<_> = cols.iter().map(|c| c.mysql_binary).collect();
        assert_eq!(
            declared,
            [
                Some(MysqlBinary {
                    len: 4,
                    fixed: true
                }),
                Some(MysqlBinary {
                    len: 16,
                    fixed: false
                }),
                None,
            ]
        );
    }
}
