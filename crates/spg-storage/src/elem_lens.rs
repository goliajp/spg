//! The element length a `char(n)[]` / `varchar(n)[]` column declares, in a
//! table's image appendix (FILE_VERSION 117+):
//! `[u16 count]([u16 col_pos][u32 n]) × count`. An older image has none.

use alloc::format;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_u16, write_u32};
use crate::{ColumnSchema, StorageError};

pub(crate) fn write(columns: &[ColumnSchema], out: &mut Vec<u8>) {
    let lens: Vec<(usize, u32)> = columns
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.elem_len.map(|n| (i, n)))
        .collect();
    write_u16(out, u16::try_from(lens.len()).expect("≤ 65k columns/table"));
    for (pos, n) in lens {
        write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
        write_u32(out, n);
    }
}

pub(crate) fn read(
    cur: &mut Cursor<'_>,
    columns: &mut [ColumnSchema],
    table_name: &str,
) -> Result<(), StorageError> {
    for _ in 0..cur.read_u16()? {
        let pos = cur.read_u16()? as usize;
        let n = cur.read_u32()?;
        match columns.get_mut(pos) {
            Some(col) if n > 0 => col.elem_len = Some(n),
            _ => {
                return Err(StorageError::Corrupt(format!(
                    "element length appendix: column {pos}, length {n} for table {table_name:?}"
                )));
            }
        }
    }
    Ok(())
}
