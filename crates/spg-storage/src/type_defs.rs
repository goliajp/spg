//! Creating, replacing and dropping user-defined types: enums, domains and
//! composite types, each with its OIDs.

use alloc::format;
use alloc::string::{String, ToString};

use crate::{Catalog, CompositeDef, DomainDef, EnumDef, NonTableKind, OidClass, StorageError};

impl Catalog {
    /// Install a new ENUM type; a name taken by an enum is refused.
    pub fn create_enum_type(&mut self, def: EnumDef) -> Result<(), StorageError> {
        if self.enum_types.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "type \"{}\" already exists",
                def.name
            )));
        }
        self.mark_nontable_dirty(NonTableKind::EnumType, &def.name);
        self.assign_type_oids(&def.name);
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
            self.forget_type_oids(name);
        }
        gone
    }

    /// Install a DOMAIN; a name taken by a domain is refused.
    pub fn create_domain_type(&mut self, def: DomainDef) -> Result<(), StorageError> {
        if self.domain_types.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "domain \"{}\" already exists",
                def.name
            )));
        }
        self.mark_nontable_dirty(NonTableKind::DomainType, &def.name);
        self.assign_type_oids(&def.name);
        self.domain_types.make_mut().insert(def.name.clone(), def);
        Ok(())
    }

    /// Drop a DOMAIN by name.
    pub fn drop_domain_type(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::DomainType, name);
        let gone = self.domain_types.make_mut().remove(name).is_some();
        if gone {
            self.forget_type_oids(name);
        }
        gone
    }

    /// Install a new COMPOSITE type; a name already registered is refused.
    pub fn create_composite_type(&mut self, def: CompositeDef) -> Result<(), StorageError> {
        if self.composite_types.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "type \"{}\" already exists",
                def.name
            )));
        }
        self.mark_nontable_dirty(NonTableKind::CompositeType, &def.name);
        self.assign_type_oids(&def.name);
        self.assign_oid(OidClass::CompositeRelation, &def.name);
        self.composite_types
            .make_mut()
            .insert(def.name.clone(), def);
        Ok(())
    }

    /// Drop a COMPOSITE type by name; `true` when one was removed.
    pub fn drop_composite_type(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::CompositeType, name);
        let gone = self.composite_types.make_mut().remove(name).is_some();
        if gone {
            self.forget_type_oids(name);
            self.forget_oid(OidClass::CompositeRelation, name);
        }
        gone
    }

    /// A composite type's new fields in place of its old ones (`ALTER TYPE`).
    pub fn replace_composite_type(&mut self, def: CompositeDef) {
        self.mark_nontable_dirty(NonTableKind::CompositeType, &def.name);
        self.composite_types
            .make_mut()
            .insert(def.name.clone(), def);
    }

    /// A domain's new definition in place of its old one (`ALTER DOMAIN`), same OID.
    pub fn replace_domain_type(&mut self, def: DomainDef) {
        self.mark_nontable_dirty(NonTableKind::DomainType, &def.name);
        self.domain_types.make_mut().insert(def.name.clone(), def);
    }

    /// `ALTER TYPE … ADD VALUE`; `Ok(false)` when `if_not_exists` met a label it has.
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
            .ok_or_else(|| missing_type(type_name))?;
        if def.labels.iter().any(|l| l == label) {
            if if_not_exists {
                return Ok(false);
            }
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

    /// `ALTER TYPE t RENAME VALUE 'old' TO 'new'` in place, keeping the sort position.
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
            .ok_or_else(|| missing_type(type_name))?;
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

fn missing_type(key: &str) -> StorageError {
    let shown = spg_sql::namespace::display_key(key);
    StorageError::Corrupt(format!("type \"{shown}\" does not exist"))
}
