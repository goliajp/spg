//! The `[]`s a column's or a composite field's type was declared with,
//! which `pg_attribute.attndims` reports (FILE_VERSION 153+). A table's
//! appendix and the catalog's section list each one that is not `Some(0)`:
//! `[u16 count]([u16 pos][u8 n]) × count` per table, `[u32 count]([str
//! type][u16 field][u8 n]) × count` for the composites, `u8::MAX` for one
//! an older image never recorded. An older image records none.

use alloc::format;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, ColumnSchema, StorageError};

const UNRECORDED: u8 = u8::MAX;

fn byte(n: Option<u8>) -> u8 {
    n.unwrap_or(UNRECORDED)
}

fn read_byte(cur: &mut Cursor<'_>) -> Result<Option<u8>, StorageError> {
    let n = cur.read_u8()?;
    Ok((n != UNRECORDED).then_some(n))
}

pub(crate) fn write(columns: &[ColumnSchema], out: &mut Vec<u8>) {
    let listed: Vec<(usize, Option<u8>)> = (columns.iter().enumerate())
        .filter(|(_, c)| c.array_ndims != Some(0))
        .map(|(i, c)| (i, c.array_ndims))
        .collect();
    write_u16(
        out,
        u16::try_from(listed.len()).expect("≤ 65k columns/table"),
    );
    for (pos, n) in listed {
        write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
        out.push(byte(n));
    }
}

/// A table's appendix in an image of FILE_VERSION `version`; an older one leaves them unrecorded.
pub(crate) fn read(
    version: u8,
    cur: &mut Cursor<'_>,
    columns: &mut [ColumnSchema],
    table_name: &str,
) -> Result<(), StorageError> {
    if version < 153 {
        return Ok(());
    }
    for c in columns.iter_mut() {
        c.array_ndims = Some(0);
    }
    for _ in 0..cur.read_u16()? {
        let pos = cur.read_u16()? as usize;
        let n = read_byte(cur)?;
        let Some(col) = columns.get_mut(pos) else {
            return Err(StorageError::Corrupt(format!(
                "array dimensions appendix: column {pos} for table {table_name:?}"
            )));
        };
        col.array_ndims = n;
    }
    Ok(())
}

impl Catalog {
    pub(crate) fn write_field_ndims(&self, out: &mut Vec<u8>) {
        let listed: Vec<(&str, usize, Option<u8>)> = (self.composite_types.values())
            .flat_map(|d| {
                (d.field_ndims.iter().enumerate())
                    .filter(|(_, n)| **n != Some(0))
                    .map(move |(i, n)| (d.name.as_str(), i, *n))
            })
            .collect();
        write_u32(out, u32::try_from(listed.len()).expect("< 4G fields"));
        for (name, i, n) in listed {
            write_str(out, name);
            write_u16(out, u16::try_from(i).expect("< 64k fields"));
            out.push(byte(n));
        }
    }

    pub(crate) fn read_field_ndims(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let types = self.composite_types.make_mut();
        for d in types.values_mut() {
            d.field_ndims = alloc::vec![Some(0); d.fields.len()];
        }
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let i = usize::from(cur.read_u16()?);
            let n = read_byte(cur)?;
            if let Some(slot) = types.get_mut(&name).and_then(|d| d.field_ndims.get_mut(i)) {
                *slot = n;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DataType;

    fn cols(ndims: [Option<u8>; 4]) -> Vec<ColumnSchema> {
        (ndims.into_iter())
            .map(|n| ColumnSchema {
                array_ndims: n,
                ..ColumnSchema::new("c", DataType::IntArray, true)
            })
            .collect()
    }

    #[test]
    fn declared_and_unrecorded_counts_read_back() {
        let written = [Some(0), Some(2), None, Some(3)];
        let mut out = Vec::new();
        write(&cols(written), &mut out);
        // the three not Some(0), the unrecorded one as u8::MAX
        assert_eq!(out, [3, 0, 1, 0, 2, 2, 0, 0xff, 3, 0, 3]);
        let mut back = cols([Some(7); 4]);
        read(153, &mut Cursor::new(&out), &mut back, "t").unwrap();
        let got: Vec<Option<u8>> = back.iter().map(|c| c.array_ndims).collect();
        assert_eq!(got, written);
        // an older image has no appendix and records none
        let mut old = cols([None; 4]);
        read(152, &mut Cursor::new(&[]), &mut old, "t").unwrap();
        assert!(old.iter().all(|c| c.array_ndims.is_none()));
    }
}
