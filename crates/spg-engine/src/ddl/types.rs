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
            spg_sql::ast::TypeKind::Range(o) => return self.exec_create_range_type(s.name, o),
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
                field_collations,
                field_ndims,
                field_precision_warnings,
                field_typmods,
            } => {
                // an attribute-less composite is legal PG; duplicate field names are not
                for i in 0..fields.len() {
                    for j in (i + 1)..fields.len() {
                        if fields[i].0.eq_ignore_ascii_case(&fields[j].0) {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "column \"{}\" specified more than once",
                                fields[i].0
                            )));
                        }
                    }
                }
                let mut warnings = field_precision_warnings.into_iter();
                let mut resolved_fields = alloc::vec::Vec::with_capacity(fields.len());
                let mut user_keys = alloc::vec::Vec::with_capacity(fields.len());
                let mut collations = alloc::vec::Vec::with_capacity(fields.len());
                let written = field_collations.into_iter().chain(core::iter::repeat(None));
                for (((fname, fty), user), coll) in
                    fields.into_iter().zip(field_user_types).zip(written)
                {
                    let (ty, key) = self.resolve_field_type(fty, user.as_deref())?;
                    // each attribute warns as its type is bound, up to one that is not found
                    if let Some(message) = warnings.next().flatten() {
                        self.warning(message);
                    }
                    collations.push(self.field_collation(coll, ty, key.as_deref())?);
                    resolved_fields.push((fname, ty));
                    user_keys.push(key);
                }
                let field_user_types = user_keys;
                let def = spg_storage::CompositeDef {
                    name: s.name.clone(),
                    fields: resolved_fields,
                    field_user_types,
                    field_collations: collations,
                    field_ndims: field_ndims.into_iter().map(Some).collect(),
                    // a release before this one kept no modifier, and rounded nothing to one
                    field_typmods: if crate::replay_mode::older_release() {
                        alloc::vec![-1; field_typmods.len()]
                    } else {
                        field_typmods
                    },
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

impl Engine {
    /// `ALTER TYPE … RENAME TO`: the type keeps its schema, and the views
    /// casting to it follow it.
    pub(super) fn rename_user_type(
        &mut self,
        name: &str,
        new_name: &str,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let key = cat
            .user_type_key(name)
            .unwrap_or_else(|| spg_sql::namespace::unreached_key(name));
        let renamed = spg_sql::namespace::sibling_key(&key, new_name);
        if type_name_taken(cat, &renamed) {
            return Err(type_exists(&renamed));
        }
        let views = self.views_casting_to(&key, Some(&renamed));
        let before = self.active_catalog().clone();
        if !self.active_catalog_mut().rename_type(&key, &renamed) {
            return Err(EngineError::Unsupported(alloc::format!(
                "type \"{name}\" does not exist"
            )));
        }
        self.store_view_bodies(views);
        self.follow_type_rename(&before, &key, &renamed);
        Ok(())
    }

    /// A composite field's stored type and the key of the user type it
    /// names: a composite is resolved through the key, an enum's labels and
    /// a domain's checks hold for the field, and a domain stores its base.
    pub(crate) fn resolve_field_type(
        &self,
        ty: spg_sql::ast::ColumnTypeName,
        user: Option<&str>,
    ) -> Result<(spg_storage::DataType, Option<alloc::string::String>), EngineError> {
        let cat = self.active_catalog();
        let ty = column_type_to_data_type(ty);
        let Some(n) = user else {
            self.require_data_type_usage(ty)?;
            return Ok((ty, None));
        };
        // an array of it is named as written, `mood[]`
        let brackets = if ty == spg_storage::DataType::TextArray {
            "[]"
        } else {
            ""
        };
        let key = cat.user_type_key(n).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("type \"{n}{brackets}\" does not exist"))
        })?;
        self.require_type_usage(&key)?;
        let stored = cat.domain_types().get(&key).map_or(ty, |d| d.base_type);
        Ok((stored, Some(key)))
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
        || cat.range_type_of(key).is_some()
}

pub(crate) fn type_exists(key: &str) -> EngineError {
    EngineError::Storage(spg_storage::StorageError::DuplicateType {
        name: bare_of(key).into(),
        hint: false,
    })
}
