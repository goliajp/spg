//! The collation each domain declares or inherits. In the image from
//! FILE_VERSION 144: `[u32 count]([str domain][str collation]) × count`,
//! only the domains that have one; an older image has none.

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};
use alloc::vec::Vec;

impl Catalog {
    pub(crate) fn write_domain_collations(&self, out: &mut Vec<u8>) {
        let with: Vec<_> = self
            .domain_types
            .iter()
            .filter_map(|(k, d)| Some((k, d.collation.as_deref()?)))
            .collect();
        write_u32(out, u32::try_from(with.len()).expect("< 4G domains"));
        for (name, coll) in with {
            write_str(out, name);
            write_str(out, coll);
        }
    }

    pub(crate) fn read_domain_collations(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let coll = cur.read_str()?;
            let Some(d) = self.domain_types.make_mut().get_mut(&name) else {
                return Err(StorageError::Corrupt(alloc::format!(
                    "a collation for domain {name}, which is not in the image"
                )));
            };
            d.collation = Some(coll);
        }
        Ok(())
    }
}
