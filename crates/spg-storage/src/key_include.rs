//! The columns a primary key or unique constraint's index carries beside
//! the key (`UNIQUE (a) INCLUDE (b)`), in a table's image appendix
//! (FILE_VERSION 142+): `[u16 count]([u16 constraint][u16 n]([u16 col_pos]) × n) × count`
//! for each constraint that has any. An older image has none.

use alloc::format;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_u16};
use crate::{StorageError, UniquenessConstraint};

pub(crate) fn write(keys: &[UniquenessConstraint], out: &mut Vec<u8>) {
    let with: Vec<(usize, &UniquenessConstraint)> = keys
        .iter()
        .enumerate()
        .filter(|(_, k)| !k.included.is_empty())
        .collect();
    write_u16(
        out,
        u16::try_from(with.len()).expect("≤ 65k constraints/table"),
    );
    for (i, k) in with {
        write_u16(out, u16::try_from(i).expect("≤ 65k constraints/table"));
        write_u16(
            out,
            u16::try_from(k.included.len()).expect("≤ 65k columns/table"),
        );
        for &pos in &k.included {
            write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
        }
    }
}

pub(crate) fn read(
    cur: &mut Cursor<'_>,
    keys: &mut [UniquenessConstraint],
    table_name: &str,
) -> Result<(), StorageError> {
    for _ in 0..cur.read_u16()? {
        let i = cur.read_u16()? as usize;
        let n = cur.read_u16()? as usize;
        let mut cols = Vec::with_capacity(n);
        for _ in 0..n {
            cols.push(cur.read_u16()? as usize);
        }
        let Some(k) = keys.get_mut(i) else {
            return Err(StorageError::Corrupt(format!(
                "key include appendix: constraint {i} for table {table_name:?}"
            )));
        };
        k.included = cols;
    }
    Ok(())
}
