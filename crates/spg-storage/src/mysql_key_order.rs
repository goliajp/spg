//! The order MySQL lists a table's keys in: the names as `SHOW INDEX` shows
//! them, sorted by the last MySQL DDL on the table. Kept in a table's image
//! appendix (FILE_VERSION 151+): `[u16 count]([str name]) × count`. An older
//! image has none, and its keys are listed in their computed order.

use alloc::vec::Vec;

use crate::StorageError;
use crate::codec::{Cursor, write_str, write_u16};

pub(crate) fn write(order: &[alloc::string::String], out: &mut Vec<u8>) {
    write_u16(out, u16::try_from(order.len()).expect("≤ 65k keys/table"));
    for name in order {
        write_str(out, name);
    }
}

pub(crate) fn read(cur: &mut Cursor<'_>) -> Result<Vec<alloc::string::String>, StorageError> {
    (0..cur.read_u16()?).map(|_| cur.read_str()).collect()
}
