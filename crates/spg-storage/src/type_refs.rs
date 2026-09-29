//! Where a user-defined type is used: table columns, composite type
//! fields and domains built on another domain. Renaming the type follows
//! every use; dropping it has to ask about them.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{Catalog, CompositeDef, DomainDef, EnumDef, NonTableKind, OidClass, StorageError};

/// A place that names a user-defined type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeUse {
    /// A column of a table.
    Column { table: String, column: String },
    /// A field of a composite type.
    Field { composite: String, field: String },
    /// A domain whose base is this one.
    Domain { domain: String },
}

impl Catalog {
    /// 9.0.0 — `ALTER TYPE old RENAME TO new`, for whichever of the three
    /// user type maps holds it. `false` = no such type.
    ///
    /// The caller checks first and words both refusals, because `type "x"
    /// does not exist` is PostgreSQL's sentence for a type and nothing in
    /// `StorageError` says it. Returning the bool keeps the membership
    /// test where the rename is rather than growing a second one.
    pub fn rename_type(&mut self, old: &str, new: &str) -> bool {
        let kind = if self.enum_types.contains_key(old) {
            NonTableKind::EnumType
        } else if self.composite_types.contains_key(old) {
            NonTableKind::CompositeType
        } else if self.domain_types.contains_key(old) {
            NonTableKind::DomainType
        } else {
            return false;
        };
        self.mark_nontable_dirty(kind, old);
        self.mark_nontable_dirty(kind, new);
        match kind {
            NonTableKind::EnumType => {
                if let Some(mut def) = self.enum_types.make_mut().remove(old) {
                    def.name = String::from(new);
                    self.enum_types.make_mut().insert(String::from(new), def);
                }
            }
            NonTableKind::CompositeType => {
                if let Some(mut def) = self.composite_types.make_mut().remove(old) {
                    def.name = String::from(new);
                    self.composite_types
                        .make_mut()
                        .insert(String::from(new), def);
                }
            }
            NonTableKind::DomainType => {
                if let Some(mut def) = self.domain_types.make_mut().remove(old) {
                    def.name = String::from(new);
                    self.domain_types.make_mut().insert(String::from(new), def);
                }
            }
            _ => unreachable!("kind is one of the three set just above"),
        }
        self.move_object_owner(kind, old, new);
        self.move_oid(OidClass::Type, old, new);
        self.move_oid(OidClass::CompositeRelation, old, new);
        self.retarget_type_uses(old, new);
        true
    }

    /// Every place that names the type keyed `key`: columns in table
    /// order, then composite fields, then domains.
    #[must_use]
    pub fn type_uses(&self, key: &str) -> Vec<TypeUse> {
        let mut out = Vec::new();
        for table in self.table_names() {
            let Some(t) = self.get(&table) else {
                continue;
            };
            for c in &t.schema().columns {
                let named = [
                    &c.user_enum_type,
                    &c.user_domain_type,
                    &c.user_composite_type,
                ];
                if named.iter().any(|n| n.as_deref() == Some(key)) {
                    out.push(TypeUse::Column {
                        table: table.clone(),
                        column: c.name.clone(),
                    });
                }
            }
        }
        for (name, def) in self.composite_types.iter() {
            for ((field, _), user) in def.fields.iter().zip(&def.field_user_types) {
                if user.as_deref() == Some(key) {
                    out.push(TypeUse::Field {
                        composite: name.clone(),
                        field: field.clone(),
                    });
                }
            }
        }
        for (name, def) in self.domain_types.iter() {
            if def.base_domain.as_deref() == Some(key) {
                out.push(TypeUse::Domain {
                    domain: name.clone(),
                });
            }
        }
        out
    }

    /// Point every use of `old` at `new`.
    fn retarget_type_uses(&mut self, old: &str, new: &str) {
        let swap = |slot: &mut Option<String>| {
            if slot.as_deref() == Some(old) {
                *slot = Some(String::from(new));
            }
        };
        for u in self.type_uses(old) {
            match u {
                TypeUse::Column { table, column } => {
                    if let Some(t) = self.get_mut(&table)
                        && let Some(c) =
                            t.schema_mut().columns.iter_mut().find(|c| c.name == column)
                    {
                        swap(&mut c.user_enum_type);
                        swap(&mut c.user_domain_type);
                        swap(&mut c.user_composite_type);
                    }
                }
                TypeUse::Field { composite, .. } => {
                    self.mark_nontable_dirty(NonTableKind::CompositeType, &composite);
                    if let Some(def) = self.composite_types.make_mut().get_mut(&composite) {
                        def.field_user_types.iter_mut().for_each(swap);
                    }
                }
                TypeUse::Domain { domain } => {
                    self.mark_nontable_dirty(NonTableKind::DomainType, &domain);
                    if let Some(def) = self.domain_types.make_mut().get_mut(&domain) {
                        swap(&mut def.base_domain);
                    }
                }
            }
        }
    }

    /// Remove one field of a composite type, as a CASCADE from the type it
    /// used does.
    pub fn drop_composite_field(&mut self, composite: &str, field: &str) {
        self.mark_nontable_dirty(NonTableKind::CompositeType, composite);
        if let Some(def) = self.composite_types.make_mut().get_mut(composite)
            && let Some(at) = def.fields.iter().position(|(f, _)| f == field)
        {
            def.fields.remove(at);
            def.field_user_types.remove(at);
        }
    }
}

impl Catalog {
    /// v7.17.0 Phase 1.4 — install a new ENUM type. Errors if
    /// `name` collides with an existing enum (no IF NOT EXISTS
    /// per PG semantics for CREATE TYPE).
    pub fn create_enum_type(&mut self, def: EnumDef) -> Result<(), StorageError> {
        if self.enum_types.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "type \"{}\" already exists",
                def.name
            )));
        }
        self.mark_nontable_dirty(NonTableKind::EnumType, &def.name);
        self.assign_oid(OidClass::Type, &def.name);
        for label in &def.labels {
            let key = self.enum_label_key(&def.name, label);
            self.assign_oid(OidClass::EnumLabel, &key);
        }
        self.enum_types.make_mut().insert(def.name.clone(), def);
        Ok(())
    }

    pub fn drop_enum_type(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::EnumType, name);
        let labels = self.enum_types.get(name).map(|def| def.labels.clone());
        let gone = self.enum_types.make_mut().remove(name).is_some();
        if gone {
            for label in labels.into_iter().flatten() {
                let key = self.enum_label_key(name, &label);
                self.forget_oid(OidClass::EnumLabel, &key);
            }
            self.forget_oid(OidClass::Type, name);
        }
        gone
    }

    /// v7.17.0 Phase 1.5 — install a DOMAIN. Errors on collision
    /// with an existing domain.
    pub fn create_domain_type(&mut self, def: DomainDef) -> Result<(), StorageError> {
        if self.domain_types.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "domain \"{}\" already exists",
                def.name
            )));
        }
        self.mark_nontable_dirty(NonTableKind::DomainType, &def.name);
        self.assign_oid(OidClass::Type, &def.name);
        self.domain_types.make_mut().insert(def.name.clone(), def);
        Ok(())
    }

    /// v7.17.0 Phase 1.5 — drop a DOMAIN by name.
    pub fn drop_domain_type(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::DomainType, name);
        let gone = self.domain_types.make_mut().remove(name).is_some();
        if gone {
            self.forget_oid(OidClass::Type, name);
        }
        gone
    }

    /// v7.37.42-T2 ζ-B — install a new COMPOSITE type. Errors if
    /// `name` already exists in the composite registry (PG forbids
    /// IF NOT EXISTS on CREATE TYPE composite; the engine surfaces
    /// the collision with the existing name).
    pub fn create_composite_type(&mut self, def: CompositeDef) -> Result<(), StorageError> {
        if self.composite_types.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "type \"{}\" already exists",
                def.name
            )));
        }
        self.mark_nontable_dirty(NonTableKind::CompositeType, &def.name);
        self.assign_oid(OidClass::Type, &def.name);
        self.assign_oid(OidClass::CompositeRelation, &def.name);
        self.composite_types
            .make_mut()
            .insert(def.name.clone(), def);
        Ok(())
    }

    /// v7.37.42-T2 ζ-B — drop a COMPOSITE type by name. Returns
    /// true if a type was removed.
    pub fn drop_composite_type(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::CompositeType, name);
        let gone = self.composite_types.make_mut().remove(name).is_some();
        if gone {
            self.forget_oid(OidClass::Type, name);
            self.forget_oid(OidClass::CompositeRelation, name);
        }
        gone
    }

    /// A domain's new definition in place of its old one (`ALTER DOMAIN`):
    /// the same type, so the same OID.
    pub fn replace_domain_type(&mut self, def: DomainDef) {
        self.mark_nontable_dirty(NonTableKind::DomainType, &def.name);
        self.domain_types.make_mut().insert(def.name.clone(), def);
    }

    /// v7.37 D.55 — `ALTER TYPE … ADD VALUE`. Appends `label` to an existing
    /// enum's ordered label list, or inserts it before/after an existing label.
    /// `if_not_exists` makes a duplicate a no-op; otherwise a duplicate errors.
    /// Returns `Ok(true)` if a label was added, `Ok(false)` if it already existed
    /// (only possible under `if_not_exists`).
    pub fn add_enum_value(
        &mut self,
        type_name: &str,
        label: &str,
        if_not_exists: bool,
        position: Option<(bool, String)>,
    ) -> Result<bool, StorageError> {
        self.mark_nontable_dirty(NonTableKind::EnumType, type_name);
        let def = self
            .enum_types
            .make_mut()
            .get_mut(type_name)
            .ok_or_else(|| StorageError::Corrupt(format!("type \"{type_name}\" does not exist")))?;
        if def.labels.iter().any(|l| l == label) {
            if if_not_exists {
                return Ok(false);
            }
            // v7.39 (read01 round 49) — PG wording (42710 at the wire).
            return Err(StorageError::Corrupt(format!(
                "enum label \"{label}\" already exists"
            )));
        }
        match position {
            None => def.labels.push(label.to_string()),
            Some((is_before, anchor)) => {
                let at = def
                    .labels
                    .iter()
                    .position(|l| l == &anchor)
                    .ok_or_else(|| {
                        StorageError::Corrupt(format!(
                            "enum label \"{anchor}\" does not exist in type \"{type_name}\""
                        ))
                    })?;
                let idx = if is_before { at } else { at + 1 };
                def.labels.insert(idx, label.to_string());
            }
        }
        let key = self.enum_label_key(type_name, label);
        self.assign_oid(OidClass::EnumLabel, &key);
        Ok(true)
    }

    /// v7.39 (read01 round 49) — `ALTER TYPE t RENAME VALUE 'old' TO 'new'`.
    /// The parser used to swallow this form as a no-op, so the rename was
    /// accepted and silently ignored. Renaming in place keeps the label's
    /// sort position, which is what PG does (enumsortorder is untouched).
    pub fn rename_enum_value(
        &mut self,
        type_name: &str,
        old: &str,
        new: &str,
    ) -> Result<(), StorageError> {
        let def = self
            .enum_types
            .make_mut()
            .get_mut(type_name)
            .ok_or_else(|| StorageError::Corrupt(format!("type \"{type_name}\" does not exist")))?;
        if def.labels.iter().any(|l| l == new) {
            return Err(StorageError::Corrupt(format!(
                "enum label \"{new}\" already exists"
            )));
        }
        let at = def.labels.iter().position(|l| l == old).ok_or_else(|| {
            StorageError::Corrupt(format!("{old:?} is not an existing enum label"))
        })?;
        def.labels[at] = new.to_string();
        let (old, new) = (
            self.enum_label_key(type_name, old),
            self.enum_label_key(type_name, new),
        );
        self.move_oid(OidClass::EnumLabel, &old, &new);
        Ok(())
    }
}
