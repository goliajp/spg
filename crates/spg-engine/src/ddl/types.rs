//! `CREATE TYPE`.

use spg_sql::namespace::bare_of;

use super::*;

impl Engine {
    /// v7.17.0 Phase 1.4 — `CREATE TYPE name AS ENUM (…)` engine
    /// path. Registers the enum in the catalog with order-
    /// preserving labels. PG semantics: CREATE TYPE errors if the
    /// name is taken (no IF NOT EXISTS).
    pub(crate) fn exec_create_type(
        &mut self,
        mut s: spg_sql::ast::CreateTypeStatement,
    ) -> Result<QueryResult, EngineError> {
        s.name = self.object_create_key(&s.name)?;
        let cat = self.active_catalog();
        if type_name_taken(cat, &s.name) {
            return Err(type_exists(&s.name));
        }
        // a composite type is a relation too, so it meets a sequence
        if matches!(s.kind, spg_sql::ast::TypeKind::Composite { .. }) && cat.has_sequence(&s.name) {
            return Err(EngineError::Storage(
                spg_storage::StorageError::DuplicateTable {
                    name: bare_of(&s.name).into(),
                },
            ));
        }
        // v7.37.42-T2 ζ-B — composite types now live in their own
        // catalog registry (composite_types), parallel to enum_types
        // / domain_types. ENUM stays in enum_types as before.
        match s.kind {
            spg_sql::ast::TypeKind::Enum { labels } => {
                if labels.is_empty() {
                    return Err(EngineError::Unsupported(
                        "CREATE TYPE … AS ENUM requires at least one label".into(),
                    ));
                }
                // Reject duplicate labels per PG.
                for i in 0..labels.len() {
                    for j in (i + 1)..labels.len() {
                        if labels[i] == labels[j] {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "CREATE TYPE {:?}: duplicate ENUM label {:?}",
                                s.name,
                                labels[i]
                            )));
                        }
                    }
                }
                let def = spg_storage::EnumDef {
                    name: s.name.clone(),
                    labels,
                };
                self.active_catalog_mut()
                    .create_enum_type(def)
                    .map_err(EngineError::Storage)?;
                self.record_creator(spg_storage::NonTableKind::EnumType, &s.name);
            }
            spg_sql::ast::TypeKind::Composite {
                fields,
                field_user_types,
            } => {
                // v7.39 (round 769, F31 tranche 5 #140) — an attribute-less
                // composite is legal PG (`CREATE TYPE x AS ()`, measured); the
                // old engine-side guard doubled the parser's former refusal.
                // Reject duplicate field names per PG.
                for i in 0..fields.len() {
                    for j in (i + 1)..fields.len() {
                        if fields[i].0.eq_ignore_ascii_case(&fields[j].0) {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "CREATE TYPE {:?}: duplicate composite field {:?}",
                                s.name,
                                fields[i].0
                            )));
                        }
                    }
                }
                // Resolve each field's ColumnTypeName → DataType.
                let resolved_fields = fields
                    .into_iter()
                    .map(|(fname, fty)| (fname, column_type_to_data_type(fty)))
                    .collect::<alloc::vec::Vec<_>>();
                // A field naming a user type keeps its key: a composite is
                // resolved through it, an enum's labels and a domain's checks
                // hold for the field, and the type knows it is used here.
                let cat = self.active_catalog();
                let field_user_types = field_user_types
                    .into_iter()
                    .map(|n| match n {
                        Some(n) => cat.user_type_key(&n).map(Some).ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!("type \"{n}\" does not exist"))
                        }),
                        None => Ok(None),
                    })
                    .collect::<Result<alloc::vec::Vec<_>, _>>()?;
                for ((_, fty), user) in resolved_fields.iter().zip(&field_user_types) {
                    match user {
                        Some(k) => self.require_type_usage(k)?,
                        None => self.require_data_type_usage(*fty)?,
                    }
                }
                // A domain field stores its domain's base type.
                let resolved_fields = resolved_fields
                    .into_iter()
                    .zip(&field_user_types)
                    .map(|((fname, fty), user)| {
                        let base = user
                            .as_deref()
                            .and_then(|k| cat.domain_types().get(k))
                            .map_or(fty, |d| d.base_type);
                        (fname, base)
                    })
                    .collect();
                let def = spg_storage::CompositeDef {
                    name: s.name.clone(),
                    fields: resolved_fields,
                    field_user_types,
                };
                self.active_catalog_mut()
                    .create_composite_type(def)
                    .map_err(EngineError::Storage)?;
                self.record_creator(spg_storage::NonTableKind::CompositeType, &s.name);
            }
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }
}

/// Whether a type named `key` would meet another: a user type, or the row
/// type of a table, view or materialized view (a sequence has none).
pub(crate) fn type_name_taken(cat: &spg_storage::Catalog, key: &str) -> bool {
    cat.get_by_key(key).is_some()
        || cat.has_view(key)
        || cat.composite_types().contains_key(key)
        || cat.enum_types().contains_key(key)
        || cat.domain_types().contains_key(key)
}

pub(crate) fn type_exists(key: &str) -> EngineError {
    EngineError::Storage(spg_storage::StorageError::DuplicateType {
        name: bare_of(key).into(),
        hint: false,
    })
}
