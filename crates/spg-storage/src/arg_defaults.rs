//! Routine argument defaults in the image (FILE_VERSION 116+): an older
//! image has none, and an older binary refuses this one by its version.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_str_long, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// `[u32 count]`, then per routine with defaults `[str signature key]
    /// [u32 n]` and its `n` default texts.
    pub(crate) fn write_arg_defaults(&self, out: &mut Vec<u8>) {
        let with: Vec<(&String, &Vec<String>)> = self
            .functions
            .iter()
            .filter(|(_, f)| !f.arg_defaults.is_empty())
            .map(|(k, f)| (k, &f.arg_defaults))
            .collect();
        write_u32(out, u32::try_from(with.len()).expect("≤ 4G functions"));
        for (key, defaults) in with {
            write_str(out, key);
            write_u32(out, u32::try_from(defaults.len()).expect("≤ 4G arguments"));
            for d in defaults {
                write_str_long(out, d);
            }
        }
    }

    pub(crate) fn read_arg_defaults(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let n = cur.read_u32()? as usize;
            let defaults = (0..n)
                .map(|_| cur.read_str_long())
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(f) = self.functions.make_mut().get_mut(&key) {
                f.arg_defaults = defaults;
            }
        }
        Ok(())
    }
}
