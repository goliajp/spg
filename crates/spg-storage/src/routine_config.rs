//! The parameters a routine runs with (`SET` clauses), in the image from
//! FILE_VERSION 135: an older image has none.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_str_long, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// `[u32 count]`, then per routine with settings `[str signature key]
    /// [u32 n]` and its `n` `name=value` entries.
    pub(crate) fn write_routine_config(&self, out: &mut Vec<u8>) {
        let with: Vec<_> = (self.functions.iter())
            .filter(|(_, f)| !f.config.is_empty())
            .collect();
        write_u32(out, u32::try_from(with.len()).expect("≤ 4G functions"));
        for (key, f) in with {
            write_str(out, key);
            write_u32(out, u32::try_from(f.config.len()).expect("≤ 4G settings"));
            for entry in &f.config {
                write_str_long(out, entry);
            }
        }
    }

    pub(crate) fn read_routine_config(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let n = cur.read_u32()? as usize;
            let config = (0..n)
                .map(|_| cur.read_str_long())
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(f) = self.functions.make_mut().get_mut(&key) {
                f.config = config;
            }
        }
        Ok(())
    }
}
