//! `ALTER TABLE … REPLICA IDENTITY`: which columns name a row of the table to
//! a logical decoder. An index chosen for it must be unique, immediate, over
//! plain NOT NULL columns and not partial, as PostgreSQL requires.

use alloc::string::String;

use spg_sql::ast::ReplicaIdentity;
use spg_sql::namespace::relname;

use crate::{Engine, EngineError};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

impl Engine {
    pub(super) fn alter_replica_identity(
        &mut self,
        tbl: &str,
        identity: ReplicaIdentity,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let t = cat.get(tbl).ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound { name: tbl.into() })
        })?;
        let key = t.schema().name.clone();
        if let ReplicaIdentity::Index(name) = &identity {
            let shown = relname(&key);
            let s = t.schema();
            let constraint = s
                .uniqueness_constraints
                .iter()
                .find(|u| u.name.as_deref() == Some(name.as_str()));
            // a deferrable constraint keeps no index of its own here
            if constraint.is_some_and(|u| u.deferrable) {
                return Err(raised(
                    "0A000",
                    alloc::format!("cannot use non-immediate index \"{name}\" as replica identity"),
                ));
            }
            let Some(ix) = t.indices().iter().find(|i| i.name == *name) else {
                let elsewhere = cat
                    .iter_tables()
                    .any(|o| o.indices().iter().any(|i| i.name == *name));
                return Err(if elsewhere {
                    raised(
                        "42809",
                        alloc::format!("\"{name}\" is not an index for table \"{shown}\""),
                    )
                } else {
                    raised(
                        "42704",
                        alloc::format!("index \"{name}\" for table \"{shown}\" does not exist"),
                    )
                });
            };
            if !ix.is_unique && constraint.is_none() {
                return Err(raised(
                    "42809",
                    alloc::format!("cannot use non-unique index \"{name}\" as replica identity"),
                ));
            }
            if ix.has_expression_part() {
                return Err(raised(
                    "0A000",
                    alloc::format!("cannot use expression index \"{name}\" as replica identity"),
                ));
            }
            if ix.partial_predicate.is_some() {
                return Err(raised(
                    "0A000",
                    alloc::format!("cannot use partial index \"{name}\" as replica identity"),
                ));
            }
            let columns = core::iter::once(ix.column_position)
                .chain(ix.extra_column_positions.iter().copied());
            for c in columns {
                if let Some(col) = s.columns.get(c).filter(|col| col.nullable) {
                    return Err(raised(
                        "42809",
                        alloc::format!(
                            "index \"{name}\" cannot be used as replica identity because column \
                             \"{}\" is nullable",
                            col.name
                        ),
                    ));
                }
            }
        }
        if let Some(t) = self.active_catalog_mut().get_mut(&key) {
            t.schema_mut().replica_identity = identity;
        }
        Ok(())
    }

    /// `ALTER COLUMN … DROP NOT NULL` on a column of the replica identity
    /// index, which PostgreSQL refuses.
    pub(super) fn check_identity_column_nullable(
        &self,
        tbl: &str,
        column: &str,
    ) -> Result<(), EngineError> {
        let Some(t) = self.active_catalog().get(tbl) else {
            return Ok(());
        };
        let ReplicaIdentity::Index(name) = &t.schema().replica_identity else {
            return Ok(());
        };
        let Some(ix) = t.indices().iter().find(|i| i.name == *name) else {
            return Ok(());
        };
        let s = t.schema();
        let held = core::iter::once(ix.column_position)
            .chain(ix.extra_column_positions.iter().copied())
            .any(|c| s.columns.get(c).is_some_and(|col| col.name == column));
        if held {
            return Err(raised(
                "42P16",
                alloc::format!("column \"{column}\" is in index used as replica identity"),
            ));
        }
        Ok(())
    }
}
