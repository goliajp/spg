//! Detach a child from its partitioned parent.

use alloc::string::String;

use spg_storage::StorageError;

use crate::{Engine, EngineError};

impl Engine {
    /// v7.37.16 (16.4 + 16.5) — `ALTER TABLE parent DETACH PARTITION
    /// child [CONCURRENTLY] [FINALIZE]`.
    ///
    /// Demotes a partition back to a standalone table by clearing `partition_role`. CONCURRENTLY +
    /// FINALIZE are accepted at the parser; semantically SPG's single-engine model lets us detach
    /// atomically (PG's two-phase split addresses replication lag, which doesn't apply here).
    pub(super) fn alter_detach_partition(
        &mut self,
        parent_name: &str,
        child_name: String,
        concurrently: bool,
        _finalize: bool,
    ) -> Result<(), EngineError> {
        use spg_storage::PartitionRole;
        // the parent, by the key its partitions record
        let parent_key = {
            let parent = self.active_catalog().get(parent_name).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: parent_name.into(),
                })
            })?;
            if parent.schema().partitioned_as().is_none() {
                return Err(EngineError::Unsupported(alloc::format!(
                    "ALTER TABLE … DETACH PARTITION: {parent_name:?} is not a partition parent"
                )));
            }
            parent.schema().name.clone()
        };
        if concurrently
            && !self.in_mysql_dialect()
            && !crate::replay_mode::active()
            && self.active_catalog().iter_tables().any(|table| {
                matches!(
                    &table.schema().partition_role,
                    Some(PartitionRole::Default { parent_name }) if parent_name == &parent_key
                )
            })
        {
            return Err(EngineError::Raised {
                sqlstate: "55000".into(),
                message: "cannot detach partitions concurrently when a default partition exists"
                    .into(),
            });
        }
        // Child gate: must be a partition of THIS parent.
        {
            let child = self.active_catalog().get(&child_name).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: child_name.clone(),
                })
            })?;
            let parent_of_child = match &child.schema().partition_role {
                Some(PartitionRole::Range { parent_name, .. })
                | Some(PartitionRole::List { parent_name, .. })
                | Some(PartitionRole::Hash { parent_name, .. })
                | Some(PartitionRole::Default { parent_name }) => parent_name.clone(),
                _ => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "DETACH PARTITION: {child_name:?} is not a partition"
                    )));
                }
            };
            if parent_of_child != parent_key {
                return Err(EngineError::Unsupported(alloc::format!(
                    "DETACH PARTITION: {child_name:?} is a partition of {parent_of_child:?}, \
                     not {parent_name:?}"
                )));
            }
            crate::constraints::partition_fks::refuse_referenced_detach(
                self.active_catalog(),
                &child.schema().name,
                &self.check_snapshot(),
            )?;
        }
        // Clear role; the NOT NULL names the partition had from its parent stay.
        if let Some(key) = self
            .active_catalog()
            .get(&child_name)
            .map(|c| c.schema().name.clone())
        {
            self.freeze_not_null_names(&key, None);
        }
        let child = self
            .active_catalog_mut()
            .get_mut(&child_name)
            .expect("child existed above");
        child.schema_mut().partition_role = None;
        Ok(())
    }
}
