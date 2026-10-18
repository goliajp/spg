//! Which tables and sequences are UNLOGGED (FILE_VERSION 126), by key.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// `[u32 n]([str table] × n)[u32 m]([str sequence] × m)`.
    pub(crate) fn write_unlogged(&self, out: &mut Vec<u8>) {
        let tables: Vec<&str> = self
            .tables
            .iter()
            .filter(|t| t.schema.unlogged)
            .map(|t| t.schema.name.as_str())
            .collect();
        let sequences: Vec<&str> = self
            .sequences
            .iter()
            .filter(|(_, d)| d.unlogged)
            .map(|(k, _)| k.as_str())
            .collect();
        for keys in [tables, sequences] {
            write_u32(out, u32::try_from(keys.len()).expect("≤ 4G relations"));
            for k in keys {
                write_str(out, k);
            }
        }
    }

    pub(crate) fn read_unlogged(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            if let Some(t) = self.get_by_key_mut(&key) {
                t.schema_mut().unlogged = true;
            }
        }
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            if let Some(d) = self.sequences.make_mut().get_mut(&key) {
                d.unlogged = true;
            }
        }
        Ok(())
    }
}
