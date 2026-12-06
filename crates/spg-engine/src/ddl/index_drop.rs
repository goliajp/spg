use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, is_qualified, written_relation_key};
use spg_storage::Catalog;

use crate::system_catalog::ri_triggers::key_index_oid;
use crate::system_catalog::{CatalogIndex, catalog_indexes, index_for_key, pg_fk_conname};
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
        cascade: bool,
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
        check_dependencies(self.active_catalog(), &indexes, cascade)?;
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

fn check_dependencies(
    cat: &Catalog,
    indexes: &[CatalogIndex],
    cascade: bool,
) -> Result<(), EngineError> {
    for index in indexes {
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
        let table = cat
            .get_by_key(&index.table)
            .expect("resolved index has a table");
        if !index.is_storage || table.schema().partition_role.is_some() {
            return Err(EngineError::Raised {
                sqlstate: "0A000".into(),
                message: "dropping indexes of partitioned tables in a list is not supported".into(),
            });
        }
    }
    if !indexes.iter().any(|index| index.is_unique) {
        return Ok(());
    }
    let all = catalog_indexes(cat);
    for table in cat.iter_tables() {
        for fk in &table.schema().foreign_keys {
            let oid = key_index_oid(&all, fk);
            let Some(index) = indexes.iter().find(|index| index.oid == oid) else {
                continue;
            };
            if cascade {
                return Err(EngineError::Raised {
                    sqlstate: "0A000".into(),
                    message: "cascading from an index list to foreign keys is not supported".into(),
                });
            }
            return Err(EngineError::Hinted {
                hint: format!(
                    "DETAIL:  constraint {} on table {} depends on index {}",
                    pg_fk_conname(table, fk, &table.schema().name),
                    bare_of(&table.schema().name),
                    bare_of(&index.name),
                ),
                inner: alloc::boxed::Box::new(EngineError::Raised {
                    sqlstate: "2BP01".into(),
                    message: format!(
                        "cannot drop index {} because other objects depend on it",
                        bare_of(&index.name),
                    ),
                }),
            });
        }
    }
    Ok(())
}
