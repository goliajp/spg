//! A table's selected clustering index (FILE_VERSION 154+).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32, write_u64};
use crate::{Catalog, OidClass, StorageError, Table};

impl Table {
    /// The catalog OID selected by `ALTER TABLE … CLUSTER ON`.
    pub fn cluster_index_oid(&self) -> Option<i64> {
        self.cluster_index_oid
    }

    /// Select an index by OID, or clear the selection.
    pub fn set_cluster_index_oid(&mut self, oid: Option<i64>) {
        self.cluster_index_oid = oid;
    }
}

impl Catalog {
    pub(crate) fn remap_cluster_index_oids<'a>(
        &mut self,
        original_indexes: impl IntoIterator<Item = (&'a (OidClass, String), &'a u32)>,
        remapped: &BTreeMap<u32, u32>,
    ) {
        let selections: Vec<_> = original_indexes
            .into_iter()
            .filter(|((class, _), _)| {
                matches!(
                    class,
                    OidClass::Index | OidClass::ConstraintIndex | OidClass::IndexDecl
                )
            })
            .filter_map(|((_, key), old)| {
                let (table_oid, _) = key.split_once('/')?;
                let table_key = self.object_for_oid(OidClass::Table, table_oid.parse().ok()?)?;
                let table = self.get_by_key(table_key)?;
                (table.cluster_index_oid == Some(i64::from(*old)))
                    .then(|| (String::from(table_key), i64::from(remapped[old])))
            })
            .collect();
        for (key, new) in selections {
            self.get_by_key_mut(&key)
                .expect("clustering index owner")
                .set_cluster_index_oid(Some(new));
        }
    }

    pub(crate) fn write_cluster_indexes(&self, out: &mut Vec<u8>) {
        let entries: Vec<_> = self
            .tables
            .iter()
            .filter_map(|t| Some((&t.schema.name, t.cluster_index_oid?)))
            .collect();
        write_u32(out, u32::try_from(entries.len()).expect("≤ 4G relations"));
        for (key, oid) in entries {
            write_str(out, key);
            write_u64(out, oid as u64);
        }
    }

    pub(crate) fn read_cluster_indexes(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let oid = cur.read_u64()? as i64;
            if let Some(t) = self.get_by_key_mut(&key) {
                t.set_cluster_index_oid(Some(oid));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TableSchema;

    #[test]
    fn clustering_index_round_trips_and_older_images_default_to_none() {
        let mut cat = Catalog::new();
        cat.create_table(TableSchema::new("t", Vec::new())).unwrap();
        cat.get_mut("t")
            .unwrap()
            .set_cluster_index_oid(Some(123_456));

        let current = Catalog::deserialize(&cat.serialize()).unwrap();
        assert_eq!(current.get("t").unwrap().cluster_index_oid(), Some(123_456));

        let older = Catalog::deserialize(&cat.serialize_at(153)).unwrap();
        assert_eq!(older.get("t").unwrap().cluster_index_oid(), None);
    }
}
