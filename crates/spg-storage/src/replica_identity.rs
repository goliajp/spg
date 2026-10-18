//! Each table's REPLICA IDENTITY other than DEFAULT (FILE_VERSION 127).

use alloc::vec::Vec;

use spg_sql::ast::ReplicaIdentity;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// `[u32 n]([str table][u8 1 full | 2 nothing | 3 index][str index if 3] × n)`.
    pub(crate) fn write_replica_identities(&self, out: &mut Vec<u8>) {
        let set: Vec<_> = self
            .tables
            .iter()
            .filter(|t| t.schema.replica_identity != ReplicaIdentity::Default)
            .collect();
        write_u32(out, u32::try_from(set.len()).expect("≤ 4G relations"));
        for t in set {
            write_str(out, &t.schema.name);
            match &t.schema.replica_identity {
                ReplicaIdentity::Full => out.push(1),
                ReplicaIdentity::Nothing => out.push(2),
                ReplicaIdentity::Index(i) => {
                    out.push(3);
                    write_str(out, i);
                }
                ReplicaIdentity::Default => unreachable!("filtered out"),
            }
        }
    }

    pub(crate) fn read_replica_identities(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let identity = match cur.read_u8()? {
                1 => ReplicaIdentity::Full,
                2 => ReplicaIdentity::Nothing,
                3 => ReplicaIdentity::Index(cur.read_str()?),
                tag => {
                    return Err(StorageError::Corrupt(alloc::format!(
                        "replica identity tag {tag}"
                    )));
                }
            };
            if let Some(t) = self.get_by_key_mut(&key) {
                t.schema_mut().replica_identity = identity;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColumnSchema, DataType, TableSchema};

    #[test]
    fn identities_survive_a_snapshot() {
        let mut c = Catalog::new();
        for (name, identity) in [
            ("a", ReplicaIdentity::Default),
            ("b", ReplicaIdentity::Full),
            ("c", ReplicaIdentity::Nothing),
            ("d", ReplicaIdentity::Index("d_id".into())),
        ] {
            let mut s = TableSchema::new(
                name,
                alloc::vec![ColumnSchema::new("id", DataType::Int, false)],
            );
            s.replica_identity = identity;
            c.create_table(s).unwrap();
        }
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        for name in ["a", "b", "c", "d"] {
            assert_eq!(
                back.get(name).unwrap().schema().replica_identity,
                c.get(name).unwrap().schema().replica_identity,
                "{name}"
            );
        }
        assert_eq!(
            back.get("d").unwrap().schema().replica_identity,
            ReplicaIdentity::Index("d_id".into())
        );
    }
}
