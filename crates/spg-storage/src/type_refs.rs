//! Where a user-defined type is used: table columns, composite fields and domains over it.
//! Renaming the type follows every use; dropping it has to ask about them.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NonTableKind, OidClass};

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
    /// `ALTER TYPE old RENAME TO new` for whichever map holds it; `false` when none does.
    pub fn rename_type(&mut self, old: &str, new: &str) -> bool {
        let kind = if self.enum_types.contains_key(old) {
            NonTableKind::EnumType
        } else if self.composite_types.contains_key(old) {
            NonTableKind::CompositeType
        } else if self.domain_types.contains_key(old) {
            NonTableKind::DomainType
        } else if self.range_type_of(old).is_some() {
            return self.rename_range_type(old, new);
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
        self.follow_type_rename(old, new);
        self.move_oid(OidClass::CompositeRelation, old, new);
        self.retarget_type_uses(old, new);
        true
    }

    /// The enum a domain is declared over, through any domains between.
    #[must_use]
    pub fn domain_enum_base(&self, domain: &str) -> Option<&str> {
        self.domain_root(domain)
            .filter(|b| self.enum_types.contains_key(*b))
    }

    /// The composite type a domain is declared over, through any domains between.
    #[must_use]
    pub fn domain_composite_base(&self, domain: &str) -> Option<&str> {
        self.domain_root(domain)
            .filter(|b| self.composite_types.contains_key(*b))
    }

    /// The user type, not itself a domain, at the bottom of a domain's bases.
    fn domain_root(&self, domain: &str) -> Option<&str> {
        let mut cur = domain;
        for _ in 0..self.domain_types.len() {
            let base = self.domain_types.get(cur)?.base_domain.as_deref()?;
            if !self.domain_types.contains_key(base) {
                return Some(base);
            }
            cur = base;
        }
        None
    }

    /// Every place naming `key`: columns (a domain's by the domain), composite fields, domains.
    #[must_use]
    pub fn type_uses(&self, key: &str) -> Vec<TypeUse> {
        let mut out = Vec::new();
        for table in self.table_names() {
            let Some(t) = self.get(&table) else {
                continue;
            };
            for c in &t.schema().columns {
                let named = (c.user_domain_type.as_ref())
                    .or(c.user_enum_type.as_ref())
                    .or(c.user_composite_type.as_ref())
                    .or(c.user_range_type.as_ref());
                if named.map(String::as_str) == Some(key) {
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
    pub(crate) fn retarget_type_uses(&mut self, old: &str, new: &str) {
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
                        swap(&mut c.user_range_type);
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

    /// Remove one field of a composite type, as a CASCADE from the type it used does.
    pub fn drop_composite_field(&mut self, composite: &str, field: &str) {
        self.mark_nontable_dirty(NonTableKind::CompositeType, composite);
        if let Some(def) = self.composite_types.make_mut().get_mut(composite)
            && let Some(at) = def.fields.iter().position(|(f, _)| f == field)
        {
            // the parallel lists an older image left short are padded first
            let n = def.fields.len();
            def.field_collations.resize(n, None);
            def.field_ndims.resize(n, None);
            def.field_typmods.resize(n, -1);
            def.fields.remove(at);
            def.field_user_types.remove(at);
            def.field_collations.remove(at);
            def.field_ndims.remove(at);
            def.field_typmods.remove(at);
        }
    }
}
