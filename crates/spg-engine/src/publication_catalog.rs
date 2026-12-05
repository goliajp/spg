//! The catalogs a publication shows in: `pg_publication`, its members in
//! `pg_publication_rel` and `pg_publication_namespace`, and the tables it
//! publishes in `pg_publication_tables`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, PublicationDef, PublishedTable, Row, Value};

use crate::Engine;

type Rows = (Vec<ColumnSchema>, Vec<Row<'static>>);

pub(crate) fn pg_publication_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("pubname", DataType::Name, false),
        ColumnSchema::new("pubowner", DataType::Oid, false),
        ColumnSchema::new("puballtables", DataType::Bool, false),
        ColumnSchema::new("pubinsert", DataType::Bool, false),
        ColumnSchema::new("pubupdate", DataType::Bool, false),
        ColumnSchema::new("pubdelete", DataType::Bool, false),
        ColumnSchema::new("pubtruncate", DataType::Bool, false),
        ColumnSchema::new("pubviaroot", DataType::Bool, false),
        ColumnSchema::new("pubgencols", DataType::Char1, false),
    ]
}

fn publication_oid(cat: &Catalog, name: &str) -> Value<'static> {
    cat.publication_oid(name)
        .map_or(Value::Null, |o| Value::BigInt(i64::from(o)))
}

fn table_oid(cat: &Catalog, key: &str) -> Value<'static> {
    crate::system_catalog::relation_oid(cat, key).map_or(Value::Null, Value::BigInt)
}

/// A row filter as the catalog deparses it.
fn filter_text(cat: &Catalog, key: &str, src: &str) -> Value<'static> {
    let cols = cat
        .get(key)
        .map(|t| t.schema().columns.clone())
        .unwrap_or_default();
    let text = crate::catalog_deparse::predicate_text(src, &cols, None)
        .unwrap_or_else(|| alloc::format!("({src})"));
    Value::text(text)
}

fn is_partition(cat: &Catalog, key: &str) -> bool {
    use spg_storage::PartitionRole as R;
    cat.get(key).is_some_and(|t| {
        matches!(
            t.schema().partition_role,
            Some(R::Range { .. } | R::List { .. } | R::Hash { .. } | R::Default { .. })
        )
    })
}

/// Whether a publication can list the relation numbered `oid`: a table of
/// a user's, not temporary; `None` when there is no such relation.
pub(crate) fn is_publishable(cat: &Catalog, oid: i64) -> Option<bool> {
    let Some(key) = crate::system_catalog::relation_key_for_oid(cat, oid) else {
        let known = crate::system_catalog::relation_is_visible(cat, oid).is_some()
            || spg_sql::catalog_registry::is_catalog_relation_oid(oid)
            || spg_sql::catalog_registry::information_schema_relation_for_oid(oid).is_some();
        return known.then_some(false);
    };
    Some(crate::publications::is_publishable_key(cat, &key))
}

impl Engine {
    /// The rows of the publication catalog `view` names; `None` for another.
    pub(crate) fn publication_catalog(&self, view: &str) -> Option<Rows> {
        let cat = self.active_catalog();
        let shape = |name| {
            crate::system_catalog::synth_empty_pg_catalog(name).map_or_else(Vec::new, |(c, _)| c)
        };
        let pubs = cat.publications();
        let pub_oid = |p: &PublicationDef| publication_oid(cat, &p.name);
        let rows = match view {
            "__spg_pg_publication" => {
                let roles = crate::role_directory::RoleDirectory::of(self);
                let rows = pubs
                    .iter()
                    .map(|p| {
                        let owner = cat.publication_owner(&p.name);
                        let gencols = if p.stored_generated { "s" } else { "n" };
                        Row::new(alloc::vec![
                            pub_oid(p),
                            Value::text(p.name.clone()),
                            Value::BigInt(roles.owner_oid(owner)),
                            Value::Bool(p.all_tables),
                            Value::Bool(p.publish.insert),
                            Value::Bool(p.publish.update),
                            Value::Bool(p.publish.delete),
                            Value::Bool(p.publish.truncate),
                            Value::Bool(p.via_root),
                            Value::Char1(gencols.as_bytes()[0]),
                        ])
                    })
                    .collect();
                return Some((pg_publication_schema(), rows));
            }
            "__spg_pg_publication_rel" => pubs
                .iter()
                .flat_map(|p| p.tables.iter().map(move |t| (p, t)))
                .map(|(p, t)| {
                    let attrs = t.columns.as_ref().map_or(Value::Null, |cols| {
                        let schema = cat.get(&t.table).map(|t| t.schema());
                        Value::Int2Vector(
                            cols.iter()
                                .filter_map(|c| {
                                    let s = schema?;
                                    let pos = s.columns.iter().position(|col| col.name == *c)?;
                                    Some(s.attnum_of(pos))
                                })
                                .collect(),
                        )
                    });
                    Row::new(alloc::vec![
                        cat.published_table_oid(&p.name, &t.table)
                            .map_or(Value::Null, |o| Value::BigInt(i64::from(o))),
                        pub_oid(p),
                        table_oid(cat, &t.table),
                        t.filter
                            .as_deref()
                            .map_or(Value::Null, |f| filter_text(cat, &t.table, f)),
                        attrs,
                    ])
                })
                .collect(),
            "__spg_pg_publication_namespace" => pubs
                .iter()
                .flat_map(|p| p.schemas.iter().map(move |s| (p, s)))
                .map(|(p, s)| {
                    Row::new(alloc::vec![
                        cat.published_schema_oid(&p.name, s)
                            .map_or(Value::Null, |o| Value::BigInt(i64::from(o))),
                        pub_oid(p),
                        Value::BigInt(crate::system_catalog::schema_oid(cat, s)),
                    ])
                })
                .collect(),
            "__spg_pg_publication_tables" => pubs
                .iter()
                .flat_map(|p| {
                    self.published_tables(p)
                        .into_iter()
                        .map(move |(key, listed)| (p, key, listed))
                })
                .filter_map(|(p, key, listed)| {
                    let t = cat.get(&key)?.schema();
                    let attnames: Vec<Option<String>> =
                        match listed.and_then(|l| l.columns.as_ref()) {
                            Some(cols) => cols.iter().cloned().map(Some).collect(),
                            None => t
                                .columns
                                .iter()
                                .filter(|c| p.stored_generated || c.generated_stored_expr.is_none())
                                .map(|c| Some(c.name.clone()))
                                .collect(),
                        };
                    let filter = listed.and_then(|l| l.filter.as_deref());
                    Some(Row::new(alloc::vec![
                        Value::text(p.name.clone()),
                        Value::text(String::from(cat.listed_schema(&key))),
                        Value::text(String::from(cat.listed_name(&key).unwrap_or(&key))),
                        Value::ElemArray(spg_storage::ArrayElem::Name, attnames),
                        filter.map_or(Value::Null, |f| filter_text(cat, &key, f)),
                    ]))
                })
                .collect(),
            _ => return None,
        };
        Some((shape(view), rows))
    }

    /// `pg_get_publication_tables(VARIADIC name text[])`: per table each
    /// named publication publishes, its columns' numbers and its row filter.
    pub(crate) fn publication_tables_fn(
        &self,
        names: &[Value<'static>],
    ) -> Result<Vec<Row<'static>>, crate::EngineError> {
        let cat = self.active_catalog();
        let mut wanted: Vec<String> = Vec::new();
        for v in names {
            match v {
                Value::Text(s) => wanted.push(String::from(s.as_ref())),
                Value::TextArray(items) | Value::ElemArray(_, items) => {
                    wanted.extend(items.iter().flatten().cloned());
                }
                _ => {}
            }
        }
        let mut rows = Vec::new();
        for name in wanted {
            let Some(p) = cat.publication(&name) else {
                return Err(crate::EngineError::Raised {
                    sqlstate: "42704".into(),
                    message: alloc::format!("publication \"{name}\" does not exist"),
                });
            };
            for (key, listed) in self.published_tables(&p) {
                let Some(t) = cat.get(&key).map(|t| t.schema()) else {
                    continue;
                };
                let listed_cols = listed.and_then(|l| l.columns.as_ref());
                let attrs = t
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| match listed_cols {
                        Some(cols) => cols.contains(&c.name),
                        None => p.stored_generated || c.generated_stored_expr.is_none(),
                    })
                    .map(|(pos, _)| t.attnum_of(pos))
                    .collect();
                rows.push(Row::new(alloc::vec![
                    publication_oid(cat, &p.name),
                    table_oid(cat, &key),
                    Value::Int2Vector(attrs),
                    listed
                        .and_then(|l| l.filter.as_deref())
                        .map_or(Value::Null, |f| filter_text(cat, &key, f)),
                ]));
            }
        }
        Ok(rows)
    }

    /// The tables `p` publishes, each with the entry that lists it (or the
    /// partitioned table above it): a partitioned table by its leaves,
    /// unless it publishes through its root.
    pub(crate) fn published_tables<'a>(
        &self,
        p: &'a PublicationDef,
    ) -> Vec<(String, Option<&'a PublishedTable>)> {
        let cat = self.active_catalog();
        let ordinary = |key: &String| {
            let bare = spg_sql::namespace::bare_of(key);
            !bare.starts_with(Catalog::TEMP_NAME_MARKER)
                && !bare.starts_with(Catalog::INTERNAL_NAME_MARKER)
                && !cat.materialized_views().contains_key(key)
                && cat.get_by_key(key).is_some_and(|t| !t.schema().unlogged)
        };
        let mut picked: Vec<(String, Option<&PublishedTable>)> = Vec::new();
        if p.all_tables {
            for key in cat.visible_relation_keys().into_iter().filter(ordinary) {
                if !p.except.contains(&key) {
                    picked.push((key, None));
                }
            }
        } else {
            for t in &p.tables {
                picked.push((t.table.clone(), Some(t)));
            }
            for key in cat.visible_relation_keys().into_iter().filter(ordinary) {
                let schema = spg_sql::namespace::schema_of(&key);
                if p.schemas.iter().any(|s| s == schema) {
                    picked.push((key, None));
                }
            }
        }
        let mut out: Vec<(String, Option<&PublishedTable>)> = Vec::new();
        for (key, listed) in picked {
            // a table its schema publishes is published whole
            let schema = spg_sql::namespace::schema_of(&key);
            let listed = listed.filter(|_| !p.schemas.iter().any(|s| s == schema));
            let expanded = if p.via_root {
                if is_partition(cat, &key) && p.all_tables {
                    Vec::new()
                } else {
                    alloc::vec![key]
                }
            } else if crate::partition::is_partition_parent(cat, &key) {
                let mut leaves = Vec::new();
                let mut stack = alloc::vec![key];
                while let Some(k) = stack.pop() {
                    if crate::partition::is_partition_parent(cat, &k) {
                        stack.extend(
                            crate::partition::children_of_parent(cat, &k)
                                .into_iter()
                                .rev(),
                        );
                    } else {
                        leaves.push(k);
                    }
                }
                leaves
            } else {
                alloc::vec![key]
            };
            for k in expanded {
                if !out.iter().any(|(o, _)| *o == k) {
                    out.push((k, listed));
                }
            }
        }
        out
    }

    /// Every table: its catalog key, its OID (which a rename or a move to
    /// another schema keeps) and, for a partition, its partitioned table's
    /// key.
    #[must_use]
    pub fn catalog_tables(&self) -> Vec<(String, u32, Option<String>)> {
        use spg_storage::PartitionRole as R;
        let cat = self.active_catalog();
        cat.iter_tables()
            .filter_map(|t| {
                let key = &t.schema().name;
                let parent = match &t.schema().partition_role {
                    Some(
                        R::Range { parent_name, .. }
                        | R::List { parent_name, .. }
                        | R::Hash { parent_name, .. }
                        | R::Default { parent_name },
                    ) => Some(parent_name.clone()),
                    _ => None,
                };
                let oid = cat.oid_of(spg_storage::OidClass::Table, key)?;
                Some((key.clone(), oid, parent))
            })
            .collect()
    }
}
