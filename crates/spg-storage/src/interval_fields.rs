//! The fields an `interval` column keeps (`interval hour to minute`), kept
//! beside the column in a table's image appendix (FILE_VERSION 140+):
//! `[u16 count]([u16 col_pos][u8 fields]) × count`. Its precision is the
//! column's time precision. An older image has none.

use alloc::format;
use alloc::vec::Vec;

use spg_sql::interval_typmod::IntervalFields;

use crate::codec::{Cursor, write_u16};
use crate::{ColumnSchema, StorageError};

pub(crate) fn write(columns: &[ColumnSchema], out: &mut Vec<u8>) {
    let declared: Vec<(usize, IntervalFields)> = columns
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.interval_fields.map(|f| (i, f)))
        .collect();
    write_u16(
        out,
        u16::try_from(declared.len()).expect("≤ 65k columns/table"),
    );
    for (pos, f) in declared {
        write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
        out.push(f.code());
    }
}

pub(crate) fn read(
    cur: &mut Cursor<'_>,
    columns: &mut [ColumnSchema],
    table_name: &str,
) -> Result<(), StorageError> {
    for _ in 0..cur.read_u16()? {
        let pos = cur.read_u16()? as usize;
        let code = cur.read_u8()?;
        match (columns.get_mut(pos), IntervalFields::from_code(code)) {
            (Some(col), Some(f)) => col.interval_fields = Some(f),
            _ => {
                return Err(StorageError::Corrupt(format!(
                    "interval fields appendix: column {pos}, fields {code} for table {table_name:?}"
                )));
            }
        }
    }
    Ok(())
}
