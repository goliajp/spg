//! `DROP SCHEMA`.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{OidClass, OperatorKey};

use super::shown_relation;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// v7.17.0 Phase 1.6 — `DROP SCHEMA [IF EXISTS] names`.
    /// Built-in schemas always reject the drop with a clear
    /// error.
    pub(crate) fn exec_drop_schema(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        for name in names {
            if self.active_catalog().schema_exists(name) {
                self.require_schema_owner(name)?;
            }
            // RESTRICT (the default) refuses what the schema holds, CASCADE
            // takes it; PostgreSQL 18.6's sentences, measured
            let owned = self.relations_in_schema(name);
            let mut functions = self.functions_in_schema(name);
            functions.extend(self.types_in_schema(name));
            functions.extend(self.conversions_in_schema(name));
            functions.extend(self.collations_in_schema(name));
            functions.extend(self.ts_configs_in_schema(name));
            functions.extend(self.aggregates_in_schema(name));
            let stats = self.statistics_in_schema(name);
            let operators = self.operators_in_schema(name);
            if let Some(pinned) = self.pinned_among(&functions) {
                return Err(pinned);
            }
            // a column elsewhere that declares one of its collations
            let collated: Vec<(
                Vec<(String, String)>,
                Vec<String>,
                Vec<(&'static str, String)>,
            )> = functions
                .iter()
                .filter_map(|(k, _)| k.strip_prefix(COLLATION_MARK))
                .map(|k| {
                    let columns = self.collation_columns(k);
                    let on = alloc::format!("collation {}", self.collation_shown(k));
                    let (detail, listed) = self.column_dependents(&columns, &on);
                    (columns, detail, listed)
                })
                .collect();
            if !(owned.is_empty()
                && functions.is_empty()
                && stats.is_empty()
                && operators.is_empty())
            {
                let held = self.schema_listing(&functions, &owned, &stats, &operators);
                let outside = self.outside_dependents(name, &held, &operators);
                // each held object, then what outside depends on it
                let mut listed: Vec<(&'static str, String, Option<(&'static str, String)>)> =
                    Vec::new();
                for (i, (_, kind, shown)) in held.iter().enumerate() {
                    listed.push((kind, shown.clone(), None));
                    for (_, o) in outside.iter().filter(|(at, _)| *at == i) {
                        listed.push((o.kind, o.shown.clone(), Some(o.on.clone())));
                    }
                }
                if !cascade {
                    // PostgreSQL's sentence, each dependent on its own line
                    let detail: Vec<String> = listed
                        .iter()
                        .map(|(kind, obj, on)| match on {
                            None => alloc::format!("{kind} {obj} depends on schema {name}"),
                            Some((k, o)) => alloc::format!("{kind} {obj} depends on {k} {o}"),
                        })
                        .chain(
                            collated
                                .iter()
                                .flat_map(|(_, detail, _)| detail.iter().cloned()),
                        )
                        .collect();
                    return Err(EngineError::Unsupported(alloc::format!(
                        "cannot drop schema {name} because other objects depend on it\n\
                         DETAIL:  {}\n\
                         HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                        detail.join("\n")
                    )));
                }
                // what CASCADE took, as PostgreSQL lists it; a sequence a
                // column owns goes with its table unlisted
                let listed: Vec<(&'static str, String)> = listed
                    .into_iter()
                    .map(|(kind, shown, _)| (kind, shown))
                    .chain(
                        collated
                            .iter()
                            .flat_map(|(_, _, listed)| listed.iter().cloned()),
                    )
                    .collect();
                self.notice_cascade(&listed);
                self.drop_outside(&outside)?;
                for (columns, _, _) in collated {
                    self.drop_columns(columns)?;
                }
                for (key, _) in stats {
                    self.active_catalog_mut().drop_statistics_ext(&key);
                }
                for key in operators.values() {
                    self.remove_user_operator(key);
                }
                for (key, _) in functions {
                    self.drop_schema_object(&key);
                }
                for key in owned {
                    self.drop_relation_key(&key);
                }
            }
            let was_present = self
                .active_catalog_mut()
                .drop_schema(name)
                .map_err(EngineError::Storage)?;
            if was_present {
                removed += 1;
            } else if !if_exists {
                return Err(EngineError::Storage(spg_storage::StorageError::Corrupt(
                    alloc::format!("schema \"{name}\" does not exist"),
                )));
            } else {
                // v7.39 (read01 round 46) — PG's IF EXISTS skip NOTICE.
                self.notice(alloc::format!("schema \"{name}\" does not exist, skipping"));
            }
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// The functions a schema holds: each one's key, and its name as a
    /// message shows it (`fs.g(integer)`). Functions come first in the
    /// listing; PostgreSQL lists by creation, which SPG does not record.
    pub(crate) fn functions_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        self.active_catalog()
            .functions()
            .iter()
            .filter(|(_, f)| {
                spg_sql::namespace::is_qualified(&f.name)
                    && self.active_catalog().in_schema_here(&f.name, schema)
            })
            .map(|(key, f)| {
                let shown = alloc::format!(
                    "{}({})",
                    spg_sql::namespace::display_key(&f.name),
                    crate::system_catalog::canonical_arg_types(&f.args_repr)
                );
                (key.clone(), shown)
            })
            .collect()
    }

    /// The user types a schema holds: each one's key (marked, so the two
    /// kinds cannot be confused), and its name as a message shows it.
    pub(crate) fn types_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        cat.enum_types()
            .keys()
            .chain(cat.composite_types().keys())
            .chain(cat.domain_types().keys())
            .filter(|k| spg_sql::namespace::is_qualified(k) && cat.in_schema_here(k, schema))
            .map(|k| {
                (
                    alloc::format!("{TYPE_MARK}{k}"),
                    spg_sql::namespace::display_key(k),
                )
            })
            .collect()
    }

    fn drop_schema_object(&mut self, key: &str) {
        use spg_storage::NonTableKind as N;
        if let Some(conversion) = key.strip_prefix(CONVERSION_MARK) {
            self.active_catalog_mut().drop_conversion(conversion);
            return;
        }
        if let Some(collation) = key.strip_prefix(COLLATION_MARK) {
            self.active_catalog_mut().drop_collation(collation);
            return;
        }
        if let Some(aggregate) = key.strip_prefix(AGGREGATE_MARK) {
            self.active_catalog_mut().drop_aggregate(aggregate);
            return;
        }
        if let Some(config) = key.strip_prefix(TS_CONFIG_MARK) {
            self.active_catalog_mut().drop_ts_config(config);
            return;
        }
        let Some(ty) = key.strip_prefix(TYPE_MARK) else {
            self.active_catalog_mut().drop_function_by_key(key);
            return;
        };
        let cat = self.active_catalog_mut();
        for (dropped, kind) in [
            (cat.drop_enum_type(ty), N::EnumType),
            (cat.drop_composite_type(ty), N::CompositeType),
            (cat.drop_domain_type(ty), N::DomainType),
        ] {
            if dropped {
                cat.clear_object_owner(kind, ty);
            }
        }
    }
}

impl Engine {
    /// What a schema holds, as `(kind, name)` in the order PostgreSQL lists
    /// it: the order it was made in. A sequence a column owns goes with its
    /// table and is not listed.
    fn schema_listing(
        &self,
        objects: &[(String, String)],
        relations: &[String],
        stats: &[(String, String)],
        operators: &BTreeMap<String, OperatorKey>,
    ) -> Vec<(String, &'static str, String)> {
        let cat = self.active_catalog();
        let oid = |class: OidClass, key: &str| cat.oid_of(class, key).map_or(i64::MAX, i64::from);
        let mut out: Vec<(i64, String, &'static str, String)> = Vec::new();
        for (key, shown) in objects {
            let marked = [
                (TYPE_MARK, OidClass::Type),
                (CONVERSION_MARK, OidClass::Conversion),
                (COLLATION_MARK, OidClass::Collation),
                (TS_CONFIG_MARK, OidClass::TsConfig),
                (AGGREGATE_MARK, OidClass::Function),
            ]
            .into_iter()
            .find_map(|(mark, class)| key.strip_prefix(mark).map(|k| oid(class, k)));
            let at = marked.unwrap_or_else(|| oid(OidClass::Function, key));
            out.push((at, key.clone(), object_kind(key), shown.clone()));
        }
        for k in relations {
            let kind = if cat.materialized_views().contains_key(k) {
                "materialized view"
            } else if cat.get_written(k, true).is_some() {
                "table"
            } else if cat.views_all().contains_key(k) {
                "view"
            } else if cat
                .sequences_all()
                .get(k)
                .is_some_and(|d| d.owned_by.is_none())
            {
                "sequence"
            } else {
                continue;
            };
            let at = crate::system_catalog::relation_oid(cat, k).unwrap_or(i64::MAX);
            out.push((at, k.clone(), kind, shown_relation(cat, k)));
        }
        for (key, shown) in stats {
            let at = oid(OidClass::StatisticsExt, key);
            out.push((at, key.clone(), "statistics object", shown.clone()));
        }
        for (id, key) in operators {
            let shown = crate::user_operators::signature(cat, key);
            out.push((oid(OidClass::Operator, id), id.clone(), "operator", shown));
        }
        out.sort_by_key(|(at, ..)| *at);
        out.into_iter()
            .map(|(_, key, kind, shown)| (key, kind, shown))
            .collect()
    }
}

/// Marks a type's and a conversion's key among the functions' in one
/// listing.
pub(super) const TYPE_MARK: &str = "type:";
pub(super) const CONVERSION_MARK: &str = "conversion:";
pub(super) const COLLATION_MARK: &str = "collation:";
pub(super) const TS_CONFIG_MARK: &str = "text search configuration:";
pub(super) const AGGREGATE_MARK: &str = "aggregate:";

fn object_kind(key: &str) -> &'static str {
    if key.starts_with(TYPE_MARK) {
        "type"
    } else if key.starts_with(CONVERSION_MARK) {
        "conversion"
    } else if key.starts_with(COLLATION_MARK) {
        "collation"
    } else if key.starts_with(AGGREGATE_MARK) {
        "function"
    } else if key.starts_with(TS_CONFIG_MARK) {
        "text search configuration"
    } else {
        "function"
    }
}
