//! 9.2.0 — a type's ACL: `GRANT … ON {TYPE | DOMAIN}`, `pg_type.typacl`,
//! `has_type_privilege`, and USAGE where a definition names a type.
//!
//! PostgreSQL 18.6, measured: a type starts as `{=U/owner,owner=U/owner}`
//! and holds only USAGE. An array type has no list of its own; it is the
//! element type's. Built-in types can be granted on too, in the bootstrap
//! superuser's name. Without USAGE a role cannot declare a column, a
//! composite field, a domain or a function with the type, but a query may
//! still cast to it and read or write a column that has it.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{GrantObject, GrantStatement};
use spg_storage::{AclItem, OidClass, priv_bits};

use crate::acl::list::{self, Change, Defaults};
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

pub(crate) const TYPE: Defaults = Defaults {
    owner: priv_bits::USAGE,
    public: priv_bits::USAGE,
    public_first: true,
};

/// A type a statement names: its oid and owner.
struct Named {
    oid: u32,
    owner: String,
}

fn array_refused() -> EngineError {
    EngineError::Unsupported(String::from(
        "cannot set privileges of array types\nHINT:  Set the privileges of the element type instead.",
    ))
}

impl Engine {
    fn bootstrap_role(&self) -> String {
        String::from(RoleDirectory::of(self).owner_name(None))
    }

    /// The type `written` names for a GRANT, refused as PostgreSQL refuses.
    fn type_for_grant(&self, written: &str, domain: bool) -> Result<Named, EngineError> {
        let cat = self.active_catalog();
        let lower = written.to_ascii_lowercase();
        if let Some(key) = cat.user_type_key(written) {
            if domain && !cat.domain_types().contains_key(&key) {
                return Err(EngineError::Unsupported(alloc::format!(
                    "\"{}\" is not a domain",
                    spg_sql::namespace::display_key(written)
                )));
            }
            let oid = cat.oid_of(OidClass::Type, &key).unwrap_or(0);
            let owner = crate::ddl::owner_checks::type_owner(cat, &key)
                .map_or_else(|| self.bootstrap_role(), String::from);
            return Ok(Named { oid, owner });
        }
        let element_of_user = lower
            .strip_prefix('_')
            .is_some_and(|e| cat.user_type_key(e).is_some());
        let builtin = crate::conversions::regtype_name_to_oid(&lower);
        if element_of_user
            || builtin.is_some_and(|o| crate::conversions::array_oid_element(o).is_some())
        {
            return Err(array_refused());
        }
        match builtin {
            Some(oid) if !domain => Ok(Named {
                oid: u32::try_from(oid).unwrap_or(0),
                owner: self.bootstrap_role(),
            }),
            Some(_) => Err(EngineError::Unsupported(alloc::format!(
                "\"{written}\" is not a domain"
            ))),
            None => Err(EngineError::Unsupported(alloc::format!(
                "type \"{}\" does not exist",
                spg_sql::namespace::display_key(written)
            ))),
        }
    }

    /// `GRANT | REVOKE … ON {TYPE | DOMAIN} a, b`.
    pub(crate) fn exec_grant_types(
        &mut self,
        g: &GrantStatement,
        grantees: &[String],
        grant: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        let GrantObject::Types { domain, names } = &g.object else {
            unreachable!("called for ON TYPE only");
        };
        let mut mask = 0u16;
        for p in &g.privileges {
            let bits = if p.word.eq_ignore_ascii_case("ALL") {
                priv_bits::USAGE
            } else {
                crate::acl::priv_from_word(&p.word).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "unrecognized privilege type \"{}\"",
                        p.word.to_ascii_lowercase()
                    ))
                })?
            };
            if bits & !priv_bits::USAGE != 0 {
                return Err(EngineError::Unsupported(alloc::format!(
                    "invalid privilege type {} for type",
                    p.word.to_ascii_uppercase()
                )));
            }
            mask |= bits;
        }
        if g.privileges.is_empty() {
            mask = priv_bits::USAGE;
        }
        let targets = names
            .iter()
            .map(|n| self.type_for_grant(n, *domain))
            .collect::<Result<Vec<_>, _>>()?;
        for r in grantees {
            self.acl_check_role_exists(r)?;
        }
        let change = Change {
            mask,
            grantees,
            grant,
            grant_option: g.grant_option,
        };
        for (t, name) in targets.iter().zip(names) {
            self.acl_apply_type(t, name, &change)?;
        }
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    fn acl_apply_type(
        &mut self,
        t: &Named,
        name: &str,
        change: &Change<'_>,
    ) -> Result<(), EngineError> {
        let in_force = self
            .active_catalog()
            .type_acl_of(t.oid)
            .map_or_else(|| TYPE.list(&t.owner), <[AclItem]>::to_vec);
        let shown = spg_sql::namespace::bare_of(name);
        let target = list::Target {
            kind: "type",
            name: shown,
            owner: &t.owner,
        };
        let Some((mask, grantor)) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?
        else {
            return Ok(());
        };
        let mut next = in_force;
        list::edit(
            &mut next,
            mask,
            change.grantees,
            change.grant,
            change.grant_option,
            &grantor,
        );
        self.active_catalog_mut().set_type_acl(t.oid, Some(next));
        Ok(())
    }

    /// A new user type under `key` starts with its creator's defaults.
    pub(crate) fn type_takes_defaults(&mut self, key: &str) {
        let Some(acl) = self.initial_acl_for(b'T', key) else {
            return;
        };
        if let Some(oid) = self.active_catalog().oid_of(OidClass::Type, key) {
            self.active_catalog_mut().set_type_acl(oid, Some(acl));
        }
    }

    /// `ALTER TYPE … OWNER TO`, before the owner changes: the list follows.
    pub(crate) fn type_acl_new_owner(&mut self, key: &str, new: &str) {
        let cat = self.active_catalog();
        let Some(oid) = cat.oid_of(OidClass::Type, key) else {
            return;
        };
        let Some(acl) = cat.type_acl_of(oid) else {
            return;
        };
        let mut acl = acl.to_vec();
        let old = crate::ddl::owner_checks::type_owner(cat, key)
            .map_or_else(|| self.bootstrap_role(), String::from);
        list::change_owner(&mut acl, &old, new);
        self.active_catalog_mut().set_type_acl(oid, Some(acl));
    }

    /// USAGE on every user type the columns of a table being made hold.
    pub(crate) fn require_columns_type_usage(
        &self,
        cols: &[spg_storage::ColumnSchema],
    ) -> Result<(), EngineError> {
        for c in cols {
            let user_type = [
                &c.user_enum_type,
                &c.user_domain_type,
                &c.user_composite_type,
            ];
            for key in user_type.into_iter().flatten() {
                self.require_type_usage(key)?;
            }
        }
        Ok(())
    }

    /// A definition by the current role names the user type `key`: refused
    /// without USAGE on it.
    pub(crate) fn require_type_usage(&self, key: &str) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(oid) = cat.oid_of(OidClass::Type, key) else {
            return Ok(());
        };
        let owner = crate::ddl::owner_checks::type_owner(cat, key)
            .map_or_else(|| self.bootstrap_role(), String::from);
        let roles = self.effective_users().effective_roles(self.current_role());
        if type_privs(cat.type_acl_of(oid), &owner, &roles) & priv_bits::USAGE != 0 {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for type {}",
            spg_sql::namespace::display_key(key)
        )))
    }

    /// [`Self::require_type_usage`] for a type as written in a definition,
    /// `[]` and all; a name that is no user type is someone else's problem.
    pub(crate) fn require_written_type_usage(&self, written: &str) -> Result<(), EngineError> {
        let mut t = written.trim();
        while let Some(e) = t.strip_suffix("[]") {
            t = e.trim_end();
        }
        let t = t.split('(').next().unwrap_or(t).trim();
        match self.active_catalog().user_type_key(t) {
            Some(key) => self.require_type_usage(&key),
            None => Ok(()),
        }
    }
}

/// What `roles` hold on a type whose list is `acl` and owner `owner`.
pub(crate) fn type_privs(acl: Option<&[AclItem]>, owner: &str, roles: &BTreeSet<String>) -> u16 {
    list::held(acl, TYPE, owner, roles)
}

/// `pg_type.typacl` for every row whose type has a list.
pub(crate) fn fill_typacl(
    cat: &spg_storage::Catalog,
    schema: &[spg_storage::ColumnSchema],
    rows: &mut [spg_storage::Row<'static>],
) {
    let Some(at) = schema.iter().position(|c| c.name == "typacl") else {
        return;
    };
    for r in rows {
        let acl = match r.values.first() {
            Some(spg_storage::Value::BigInt(oid)) => {
                u32::try_from(*oid).ok().and_then(|o| cat.type_acl_of(o))
            }
            _ => None,
        };
        if let Some(text) = list::render(acl) {
            r.values[at] = spg_storage::Value::text(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Engine;
    use spg_storage::OidClass;

    /// A dropped type's list goes with it: nothing in SQL can reach the old
    /// oid, so only the catalog shows a list left behind.
    #[test]
    fn a_dropped_type_leaves_no_list() {
        let mut e = Engine::new();
        e.execute("CREATE ROLE r").unwrap();
        e.execute("CREATE TYPE en AS ENUM ('a')").unwrap();
        e.execute("GRANT USAGE ON TYPE en TO r").unwrap();
        let oid = e
            .active_catalog()
            .oid_of(
                OidClass::Type,
                &spg_sql::namespace::qualified_key("public", "en"),
            )
            .expect("the type has an oid");
        assert!(e.active_catalog().type_acl_of(oid).is_some());
        e.execute("DROP TYPE en").unwrap();
        assert_eq!(e.active_catalog().type_acl_of(oid), None);
    }
}
