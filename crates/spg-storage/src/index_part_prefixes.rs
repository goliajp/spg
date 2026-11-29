//! MySQL's prefix on an index key part after the first, `KEY k (b, a(3))`,
//! as a section of the catalog image: only the parts that have one are
//! written. The first part's prefix rides with the index itself.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, Index, StorageError};

impl Index {
    /// The prefix length of key part `k` (0 is the leading part).
    #[must_use]
    pub fn part_prefix(&self, k: usize) -> Option<u32> {
        match k {
            0 => self.prefix_len,
            _ => self.extra_prefix_lens.get(k - 1).copied().flatten(),
        }
    }

    /// Whether key part `k` (0 is the leading part) is in descending order.
    #[must_use]
    pub fn part_descending(&self, k: usize) -> bool {
        match k {
            0 => self.descending,
            _ => self.extra_orders.get(k - 1).is_some_and(|o| o.descending),
        }
    }
}

impl Catalog {
    pub(crate) fn write_index_part_prefixes(&self, out: &mut Vec<u8>) {
        let mut parts: Vec<(&str, &str, usize, u32)> = Vec::new();
        for t in self.iter_tables() {
            let key = t.schema.name.as_str();
            for idx in t.indices() {
                for (k, n) in idx.extra_prefix_lens.iter().enumerate() {
                    if let Some(n) = n {
                        parts.push((key, &idx.name, k, *n));
                    }
                }
            }
        }
        write_u32(out, u32::try_from(parts.len()).expect("< 4G key parts"));
        for (key, name, k, n) in parts {
            write_str(out, key);
            write_str(out, name);
            write_u16(out, u16::try_from(k).expect("< 64k key parts"));
            write_u32(out, n);
        }
    }

    pub(crate) fn read_index_part_prefixes(
        &mut self,
        cur: &mut Cursor,
    ) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let name = cur.read_str()?;
            let k = usize::from(cur.read_u16()?);
            let n = cur.read_u32()?;
            if let Some(t) = self.get_by_key_mut(&key)
                && let Some(idx) = t.indices_mut().iter_mut().find(|i| i.name == name)
            {
                let parts = idx.extra_column_positions.len();
                idx.extra_prefix_lens.resize(parts.max(k + 1), None);
                idx.extra_prefix_lens[k] = Some(n);
            }
        }
        Ok(())
    }
}
