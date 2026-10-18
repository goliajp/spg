//! The tables and schemas a publication statement lists, resolved as
//! PostgreSQL resolves them: each table by its key, its column list in
//! column order and its row filter checked, each schema by name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{PublicationObject, PublicationTable};
use spg_storage::{Catalog, PublishedTable};

use super::{detailed, raised};
use crate::{Engine, EngineError};

/// What an object list names.
#[derive(Default)]
pub(super) struct Listed {
    pub(super) tables: Vec<PublishedTable>,
    pub(super) schemas: Vec<String>,
}

fn cannot_add(what: &str, name: &str, kind: &str) -> EngineError {
    detailed(
        raised(
            "22023",
            alloc::format!("cannot add {what} \"{name}\" to publication"),
        ),
        &alloc::format!("This operation is not supported for {kind}."),
    )
}

impl Engine {
    pub(super) fn resolve_publication_objects(
        &self,
        objs: &[PublicationObject],
    ) -> Result<Listed, EngineError> {
        let mut out = Listed::default();
        for o in objs {
            match o {
                PublicationObject::Schema(written) => {
                    let schema = self.publication_schema(written.as_deref())?;
                    if !out.schemas.contains(&schema) {
                        out.schemas.push(schema);
                    }
                }
                PublicationObject::Table(t) => self.list_publication_table(t, &mut out.tables)?,
            }
        }
        Ok(out)
    }

    /// The schema `TABLES IN SCHEMA` names; `None` is `CURRENT_SCHEMA`.
    pub(super) fn publication_schema(&self, written: Option<&str>) -> Result<String, EngineError> {
        let cat = self.active_catalog();
        let Some(name) = written else {
            return cat
                .effective_search_path()
                .into_iter()
                .find(|s| cat.schema_exists(s))
                .ok_or_else(|| {
                    raised(
                        "3F000",
                        String::from("no schema has been selected for CURRENT_SCHEMA"),
                    )
                });
        };
        if matches!(name, "pg_catalog" | "pg_toast") {
            return Err(cannot_add("schema", name, "system schemas"));
        }
        if !cat.schema_exists(name) {
            return Err(raised(
                "3F000",
                alloc::format!("schema \"{name}\" does not exist"),
            ));
        }
        Ok(String::from(name))
    }

    /// The key of the table `name` names, or PostgreSQL's refusal for what
    /// it names instead.
    pub(super) fn publication_table_key(&self, name: &str) -> Result<String, EngineError> {
        let cat = self.active_catalog();
        // a catalog's name reaches here as the parser rewrote it
        let rel = spg_sql::namespace::relname(name);
        let rel = rel.strip_prefix("__spg_").unwrap_or(rel);
        // the statement's names were bound to keys before it ran
        let key = cat.get_by_key(name).map(|t| t.schema().name.clone());
        if let Some(key) = key.or_else(|| self.table_key(name)) {
            if cat.materialized_views().contains_key(&key) {
                return Err(cannot_add("relation", rel, "materialized views"));
            }
            if spg_sql::namespace::bare_of(&key).starts_with(spg_storage::Catalog::TEMP_NAME_MARKER)
            {
                let shown = cat.listed_name(&key).unwrap_or(rel);
                return Err(cannot_add("relation", shown, "temporary tables"));
            }
            if cat.get_by_key(&key).is_some_and(|t| t.schema().unlogged) {
                return Err(cannot_add("relation", rel, "unlogged tables"));
            }
            return Ok(key);
        }
        let written = written_keys(cat, name);
        if written.iter().any(|k| cat.view(k).is_some()) {
            return Err(cannot_add("relation", rel, "views"));
        }
        if written.iter().any(|k| cat.sequences_all().contains_key(k)) {
            return Err(cannot_add("relation", rel, "sequences"));
        }
        if spg_sql::catalog_registry::catalog_relation_oid(rel).is_some() {
            return Err(cannot_add("relation", rel, "system tables"));
        }
        Err(raised(
            "42P01",
            alloc::format!(
                "relation \"{}\" does not exist",
                spg_sql::namespace::display_key(name)
            ),
        ))
    }

    fn list_publication_table(
        &self,
        t: &PublicationTable,
        out: &mut Vec<PublishedTable>,
    ) -> Result<(), EngineError> {
        let key = self.publication_table_key(&t.name)?;
        let cat = self.active_catalog();
        let table = cat.get(&key).expect("resolved by key").schema();
        let rel = String::from(spg_sql::namespace::relname(&key));
        let columns = match &t.columns {
            None => None,
            Some(written) => {
                let mut positions: Vec<usize> = Vec::new();
                for c in written {
                    let Some(pos) = table.columns.iter().position(|col| col.name == *c) else {
                        if super::row_filter::SYSTEM_COLUMNS.contains(&c.as_str()) {
                            return Err(raised(
                                "42P10",
                                alloc::format!(
                                    "cannot use system column \"{c}\" in publication column list"
                                ),
                            ));
                        }
                        return Err(raised(
                            "42703",
                            alloc::format!("column \"{c}\" of relation \"{rel}\" does not exist"),
                        ));
                    };
                    if positions.contains(&pos) {
                        return Err(raised(
                            "42710",
                            alloc::format!("duplicate column \"{c}\" in publication column list"),
                        ));
                    }
                    positions.push(pos);
                }
                positions.sort_unstable();
                Some(
                    positions
                        .iter()
                        .map(|&p| table.columns[p].name.clone())
                        .collect(),
                )
            }
        };
        let filter = match &t.filter {
            Some(e) => Some(self.checked_row_filter(table, e, t.filter_at)?),
            None => None,
        };
        let mut keys = alloc::vec![key];
        if !t.only && crate::partition::has_inheritance_children(cat, &keys[0]) {
            keys.extend(crate::partition::inheritance_descendants(cat, &keys[0]));
        }
        for (i, key) in keys.into_iter().enumerate() {
            if let Some(seen) = out.iter().find(|p| p.table == key) {
                // a descendant listed again is the same entry
                if i > 0 {
                    continue;
                }
                let what = if seen.filter.is_some() || filter.is_some() {
                    "WHERE clauses"
                } else if seen.columns.is_some() || columns.is_some() {
                    "column lists"
                } else {
                    continue;
                };
                return Err(raised(
                    "42710",
                    alloc::format!("conflicting or redundant {what} for table \"{rel}\""),
                ));
            }
            out.push(PublishedTable {
                table: key,
                columns: columns.clone(),
                filter: filter.clone(),
            });
        }
        Ok(())
    }
}

/// The keys a relation name written in a statement can mean: its own
/// when qualified, else one per schema on the search path.
fn written_keys(cat: &Catalog, name: &str) -> Vec<String> {
    if spg_sql::namespace::is_qualified(name) {
        return alloc::vec![String::from(name)];
    }
    cat.effective_search_path()
        .iter()
        .map(|s| {
            let key = spg_sql::namespace::qualified_key(s, name);
            String::from(cat.in_this_database(&key))
        })
        .collect()
}
