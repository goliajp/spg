//! The FULLTEXT keys a `CREATE TABLE … LIKE` copies. A FULLTEXT key is a
//! full-text GIN on each of its columns, which a CREATE INDEX cannot
//! rebuild (MySQL takes it for an index on a TEXT column with no prefix
//! length, 1170), so the copy gets each GIN under the source's name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::LikeSpec;
use spg_storage::{IndexKind, StorageError};

use crate::{Engine, EngineError};

impl Engine {
    pub(super) fn copy_fulltext_keys(
        &mut self,
        specs: &[LikeSpec],
        table: &str,
    ) -> Result<(), EngineError> {
        for spec in specs.iter().filter(|s| s.options.indexes) {
            let Some(src) = self.active_catalog().get(&spec.source) else {
                continue;
            };
            let columns = &src.schema().columns;
            let keys: Vec<(String, String)> = (src.indices().iter())
                .filter(|i| matches!(i.kind, IndexKind::GinFulltext(_)))
                .map(|i| (i.name.clone(), columns[i.column_position].name.clone()))
                .collect();
            let t = self.active_catalog_mut().get_mut(table).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound { name: table.into() })
            })?;
            for (name, column) in keys {
                t.add_gin_fulltext_index(name, &column)
                    .map_err(EngineError::Storage)?;
            }
        }
        Ok(())
    }
}
