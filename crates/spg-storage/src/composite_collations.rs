//! The collation each field of a composite type declares, as a section of
//! the catalog image: only the fields that declare one are written.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    pub(crate) fn write_composite_collations(&self, out: &mut Vec<u8>) {
        let declared: Vec<(&str, usize, &str)> = (self.composite_types.values())
            .flat_map(|d| {
                (d.field_collations.iter().enumerate())
                    .filter_map(move |(i, c)| Some((d.name.as_str(), i, c.as_deref()?)))
            })
            .collect();
        write_u32(out, u32::try_from(declared.len()).expect("< 4G fields"));
        for (name, i, collation) in declared {
            write_str(out, name);
            write_u16(out, u16::try_from(i).expect("< 64k fields"));
            write_str(out, collation);
        }
    }

    pub(crate) fn read_composite_collations(
        &mut self,
        cur: &mut Cursor,
    ) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let i = usize::from(cur.read_u16()?);
            let collation = cur.read_str()?;
            if let Some(d) = self.composite_types.make_mut().get_mut(&name)
                && let Some(slot) = d.field_collations.get_mut(i)
            {
                *slot = Some(collation);
            }
        }
        Ok(())
    }
}
