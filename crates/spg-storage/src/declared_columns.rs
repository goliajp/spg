//! The inherited columns a table also declares (FILE_VERSION 112+).
//!
//! Sparse: only a table with such a column is written, as its key and
//! those columns' positions. An older catalog has none, which is what
//! `CREATE TABLE … INHERITS` gives a child that declares none of its
//! parents' columns itself.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    pub(crate) fn write_declared_columns(&self, out: &mut Vec<u8>) {
        let tables: Vec<(&str, Vec<u16>)> = self
            .iter_tables()
            .filter_map(|t| {
                let at: Vec<u16> = t
                    .schema()
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.declared_locally)
                    .map(|(i, _)| u16::try_from(i).expect("≤ 65k columns/table"))
                    .collect();
                (!at.is_empty()).then_some((t.schema().name.as_str(), at))
            })
            .collect();
        write_u32(out, u32::try_from(tables.len()).expect("≤ 4G tables"));
        for (key, at) in tables {
            write_str(out, key);
            write_u16(out, u16::try_from(at.len()).expect("≤ 65k columns/table"));
            for i in at {
                write_u16(out, i);
            }
        }
    }

    pub(crate) fn read_declared_columns(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let n = cur.read_u16()?;
            let Some(t) = self.get_by_key_mut(&key) else {
                return Err(StorageError::Corrupt(alloc::format!(
                    "declared-columns appendix names no table {key:?}"
                )));
            };
            let columns = &mut t.schema_mut().columns;
            for _ in 0..n {
                let i = usize::from(cur.read_u16()?);
                let len = columns.len();
                let Some(c) = columns.get_mut(i) else {
                    return Err(StorageError::Corrupt(alloc::format!(
                        "declared-columns appendix: column {i} past {len} of {key:?}"
                    )));
                };
                c.declared_locally = true;
            }
        }
        Ok(())
    }
}
