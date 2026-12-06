use alloc::format;

use spg_storage::StorageError;

use crate::{Engine, EngineError, system_catalog::catalog_indexes};

impl Engine {
    pub(super) fn alter_cluster_index(
        &mut self,
        table: &str,
        index: Option<&str>,
    ) -> Result<(), EngineError> {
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
            let Some(index) = indexes.iter().find(|i| i.table == key && i.name == name) else {
                let table_name = spg_sql::namespace::bare_of(&key);
                return Err(EngineError::Raised {
                    sqlstate: "42704".into(),
                    message: format!("index \"{name}\" for table \"{table_name}\" does not exist"),
                });
            };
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
