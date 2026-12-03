//! A table's `PARTITION BY` clause as the role it records, for a top-level
//! partitioned table and for a partition partitioned in turn.

use alloc::vec::Vec;

use spg_sql::ast::{PartitionBySpec, PartitionKindAst};
use spg_storage::{DataType, PartitionKind, PartitionRole, TableSchema};

use crate::{Engine, EngineError};

impl Engine {
    /// The `PartitionRole::Parent` `by` makes of `schema`'s columns, its
    /// PRIMARY KEY and UNIQUE constraints checked to cover the key.
    pub(super) fn partition_parent_role(
        schema: &TableSchema,
        table_name: &str,
        by: &PartitionBySpec,
    ) -> Result<PartitionRole, EngineError> {
        let kind = match by.kind {
            PartitionKindAst::Range => PartitionKind::Range,
            PartitionKindAst::List => PartitionKind::List,
            PartitionKindAst::Hash => PartitionKind::Hash,
        };
        let mut key_column_positions = Vec::with_capacity(by.key_columns.len());
        for col_name in &by.key_columns {
            let pos = schema
                .columns
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(col_name))
                .ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "column \"{col_name}\" named in partition key does not exist"
                    ))
                })?;
            let key_ty = &schema.columns[pos].ty;
            let key_ok = matches!(
                key_ty,
                DataType::Timestamptz
                    | DataType::Timestamp
                    | DataType::Date
                    | DataType::BigInt
                    | DataType::Int
                    | DataType::SmallInt
                    | DataType::Text
                    | DataType::Varchar(_)
            ) || crate::partition::valued_kind(*key_ty);
            if !key_ok {
                let ty = crate::conversions::pg_type_name_for_error(*key_ty);
                return Err(crate::partition::raised(
                    "0A000",
                    alloc::format!(
                        "a partition key column of type {ty} is not supported: \"{col_name}\""
                    ),
                ));
            }
            key_column_positions.push(pos);
        }
        let role = PartitionRole::Parent {
            kind,
            key_column_positions,
            index_template_sources: Vec::new(),
        };
        let mut keyed = schema.clone();
        keyed.partition_role = Some(role.clone());
        for uc in &schema.uniqueness_constraints {
            let what = if uc.is_primary_key {
                "PRIMARY KEY"
            } else {
                "UNIQUE"
            };
            Self::check_partition_unique_covers_key(&keyed, table_name, what, &uc.columns)?;
        }
        Ok(role)
    }
}
