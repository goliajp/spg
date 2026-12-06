use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, is_qualified, written_relation_key};
use spg_storage::Catalog;

use crate::system_catalog::{CatalogIndex, index_for_key};
use crate::{Engine, EngineError, QueryResult};

pub(crate) fn named_index(cat: &Catalog, name: &str) -> Option<CatalogIndex> {
    if is_qualified(name) {
        return index_for_key(cat, name);
    }
    cat.effective_search_path()
        .iter()
        .find_map(|schema| index_for_key(cat, &written_relation_key(schema, name)))
}

impl Engine {
    pub(crate) fn drop_indexes(
        &mut self,
        names: &[String],
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut indexes = Vec::new();
        let mut seen = BTreeSet::new();
        for name in names {
            match named_index(self.active_catalog(), name) {
                Some(index) if seen.insert(index.oid) => indexes.push(index),
                Some(_) => {}
                None => self.drop_target_missing("index", name, if_exists)?,
            }
        }
        for index in &indexes {
            if index.backs_constraint.is_some() || index.is_exclusion {
                return Err(EngineError::Raised {
                    sqlstate: "2BP01".into(),
                    message: format!(
                        "cannot drop index {} because constraint {} on table {} requires it",
                        bare_of(&index.name),
                        bare_of(&index.name),
                        bare_of(&index.table),
                    ),
                });
            }
            if !index.is_storage {
                return Err(EngineError::Raised {
                    sqlstate: "0A000".into(),
                    message: "dropping partitioned indexes in a list is not supported".into(),
                });
            }
        }
        for index in &indexes {
            self.active_catalog_mut()
                .get_by_key_mut(&index.table)
                .expect("resolved index has a table")
                .drop_indices_named(core::slice::from_ref(&index.key_name));
        }
        if !indexes.is_empty() {
            self.sync_index_oids();
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: !indexes.is_empty() && self.catalog_change_is_committed(),
        })
    }
}
