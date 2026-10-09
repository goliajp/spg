//! How a table is partitioned, whether it is a top-level partitioned
//! table or a partition partitioned in turn.

use crate::{PartitionRole, TableSchema};

impl TableSchema {
    /// How this table is partitioned, as a top-level parent or as a
    /// partition that is partitioned in turn: a `PartitionRole::Parent`.
    #[must_use]
    pub fn partitioned_as(&self) -> Option<&PartitionRole> {
        match &self.partition_role {
            Some(r @ PartitionRole::Parent { .. }) => Some(r),
            _ => self.sub_partition.as_ref(),
        }
    }

    /// [`Self::partitioned_as`], to change.
    pub fn partitioned_as_mut(&mut self) -> Option<&mut PartitionRole> {
        match &mut self.partition_role {
            Some(r @ PartitionRole::Parent { .. }) => Some(r),
            _ => self.sub_partition.as_mut(),
        }
    }
}
