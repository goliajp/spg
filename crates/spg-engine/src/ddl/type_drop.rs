//! `DROP TYPE` and `DROP DOMAIN`. PostgreSQL 18.6 refuses to drop a type
//! something still uses — a table column, a composite type's field, a
//! domain built on it — and with CASCADE takes those along.

use spg_sql::namespace::display_key;
use spg_storage::{NonTableKind, TypeUse};

use super::*;

impl Engine {
    pub(crate) fn exec_drop_domain(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        for name in names {
            let key = self
                .active_catalog()
                .user_type_key(name)
                .unwrap_or_else(|| name.clone());
            let cat = self.active_catalog();
            if !cat.domain_types().contains_key(&key) {
                let other_type = cat.user_type_key(name).is_some()
                    || crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
                        .is_some();
                if other_type {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "\"{}\" is not a domain",
                        spg_sql::namespace::display_key(name)
                    )));
                }
                self.type_target_missing(&key, if_exists)?;
                continue;
            }
            self.require_type_owner(&key, name)?;
            self.settle_type_uses(&key, cascade)?;
            self.drop_user_type(&key);
            removed += 1;
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// `DROP TYPE` covers enums and composite types (PostgreSQL groups
    /// `CREATE TYPE … AS ENUM` and `CREATE TYPE … AS (…)` under it).
    pub(crate) fn exec_drop_type(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        for name in names {
            let key = self
                .active_catalog()
                .user_type_key(name)
                .unwrap_or_else(|| name.clone());
            let cat = self.active_catalog();
            if !cat.enum_types().contains_key(&key)
                && !cat.composite_types().contains_key(&key)
                && !cat.domain_types().contains_key(&key)
            {
                self.type_target_missing(&key, if_exists)?;
                continue;
            }
            self.require_type_owner(&key, name)?;
            self.settle_type_uses(&key, cascade)?;
            self.drop_user_type(&key);
            removed += 1;
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// Refuse the drop while anything uses the type, or with CASCADE take
    /// every use along — through domains built on it, whose own uses go
    /// too.
    fn settle_type_uses(&mut self, key: &str, cascade: bool) -> Result<(), EngineError> {
        let mut uses: Vec<(TypeUse, String)> = Vec::new();
        let mut pending = alloc::vec![String::from(key)];
        while let Some(on) = pending.pop() {
            for u in self.active_catalog().type_uses(&on) {
                if let TypeUse::Domain { domain } = &u {
                    pending.push(domain.clone());
                }
                uses.push((u, on.clone()));
            }
        }
        if uses.is_empty() {
            return Ok(());
        }
        let described = |u: &TypeUse| match u {
            TypeUse::Column { table, column } => (
                "column",
                alloc::format!("{column} of table {}", display_key(table)),
            ),
            TypeUse::Field { composite, field } => (
                "column",
                alloc::format!("{field} of composite type {}", display_key(composite)),
            ),
            TypeUse::Domain { domain } => ("type", display_key(domain)),
        };
        if !cascade {
            let mut detail = String::new();
            for (i, (u, on)) in uses.iter().enumerate() {
                let head = if i == 0 { "DETAIL:  " } else { "" };
                let (kind, what) = described(u);
                detail.push_str(&alloc::format!(
                    "{head}{kind} {what} depends on type {}\n",
                    display_key(on)
                ));
            }
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop type {} because other objects depend on it\n\
                 {detail}HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                display_key(key)
            )));
        }
        let listed: Vec<(&'static str, String)> = uses.iter().map(|(u, _)| described(u)).collect();
        self.notice_cascade(&listed);
        for (u, _) in uses {
            match u {
                TypeUse::Column { table, column } => {
                    self.drop_column_from(&table, column, true, true, super::Reach::FromParent)?;
                }
                TypeUse::Field { composite, field } => {
                    self.active_catalog_mut()
                        .drop_composite_field(&composite, &field);
                }
                TypeUse::Domain { domain } => self.drop_user_type(&domain),
            }
        }
        Ok(())
    }

    fn drop_user_type(&mut self, key: &str) {
        let cat = self.active_catalog_mut();
        if let Some(oid) = cat.oid_of(spg_storage::OidClass::Type, key) {
            cat.set_type_acl(oid, None);
        }
        if cat.drop_enum_type(key) {
            cat.clear_object_owner(NonTableKind::EnumType, key);
        }
        if cat.drop_composite_type(key) {
            cat.clear_object_owner(NonTableKind::CompositeType, key);
        }
        if cat.drop_domain_type(key) {
            cat.clear_object_owner(NonTableKind::DomainType, key);
        }
    }
}
