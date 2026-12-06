use alloc::format;

use spg_storage::StorageError;

use crate::{Engine, EngineError, system_catalog::catalog_indexes};

impl Engine {
    pub(super) fn alter_cluster_index(
        &mut self,
        table: &str,
        index: Option<&str>,
    ) -> Result<(), EngineError> {
        // older releases logged the syntax without recording a clustering selection
        if crate::replay_mode::older_release() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let key = cat
            .get(table)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound { name: table.into() })
            })?
            .schema()
            .name
            .clone();
        let oid = if let Some(name) = index {
            let indexes = catalog_indexes(cat);
            let schema = cat.listed_schema(&key);
            let table_name = cat.listed_name(&key).expect("visible ALTER TABLE target");
            let index = indexes
                .iter()
                .filter(|i| i.name == name && cat.listed_schema(&i.table) == schema)
                .min_by_key(|i| i.table != key);
            let Some(index) = index else {
                return Err(raised(
                    "42704",
                    format!("index \"{name}\" for table \"{table_name}\" does not exist"),
                ));
            };
            if index.table != key {
                return Err(raised(
                    "42809",
                    format!("\"{name}\" is not an index for table \"{table_name}\""),
                ));
            }
            // btree and GiST support clustering
            if !matches!(index.am_oid, 403 | 783) {
                return Err(raised(
                    "0A000",
                    format!(
                        "cannot cluster on index \"{name}\" because access method does not support clustering"
                    ),
                ));
            }
            if index.partial_predicate.is_some() {
                return Err(raised(
                    "0A000",
                    format!("cannot cluster on partial index \"{name}\""),
                ));
            }
            Some(index.oid)
        } else {
            None
        };
        self.active_catalog_mut()
            .get_by_key_mut(&key)
            .expect("resolved ALTER TABLE target")
            .set_cluster_index_oid(oid);
        Ok(())
    }
}

fn raised(sqlstate: &'static str, message: alloc::string::String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}
