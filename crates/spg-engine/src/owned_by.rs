//! `REASSIGN OWNED BY` and `DROP OWNED BY`: what a role owns, given to
//! another or dropped, by a role holding the privileges of each named.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::OwnedAction;

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    pub(crate) fn exec_owned_by(
        &mut self,
        roles: &[spg_sql::ast::RoleSpec],
        action: &OwnedAction,
    ) -> Result<QueryResult, EngineError> {
        let roles: Vec<String> = roles.iter().map(|r| self.role_named_by(r)).collect();
        let to = match action {
            OwnedAction::Reassign(to) => Some(self.role_named_by(to)),
            OwnedAction::Drop { .. } => None,
        };
        let to = to.as_deref();
        for r in roles.iter().map(String::as_str).chain(to) {
            if !self.role_exists(r) {
                return Err(EngineError::Unsupported(alloc::format!(
                    "role \"{r}\" does not exist"
                )));
            }
        }
        let verb = if to.is_some() { "reassign" } else { "drop" };
        for r in &roles {
            self.require_privileges_of(r, verb, "objects owned by it")?;
        }
        // a role no CREATE ROLE made owns the system's own objects
        let what = if to.is_some() {
            "reassign ownership of"
        } else {
            "drop"
        };
        if let Some(r) = roles.iter().find(|r| !self.effective_users().contains(r)) {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot {what} objects owned by role {r} because they are required by the database system"
            )));
        }
        let Some(to) = to else {
            let cascade = matches!(action, OwnedAction::Drop { cascade: true });
            for r in &roles {
                self.drop_owned(r, cascade)?;
            }
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: self.catalog_change_is_committed(),
            });
        };
        self.require_privileges_of(to, verb, "objects to it")?;
        for r in &roles {
            self.require_new_owner_may_create(r, to)?;
        }
        for r in &roles {
            self.active_catalog_mut().reassign_owned(r, to);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// As `ALTER … OWNER TO` requires it of anyone but a superuser: the new
    /// owner may create in the schema of each object `from` owns, and in
    /// the database when `from` owns a schema.
    fn require_new_owner_may_create(&self, from: &str, to: &str) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let owns = |o: Option<&str>| o.is_some_and(|o| o.eq_ignore_ascii_case(from));
        let mut keys: alloc::collections::BTreeSet<String> = cat
            .table_names()
            .into_iter()
            .filter(|k| {
                cat.get(k)
                    .is_some_and(|t| owns(t.schema().owner.as_deref()))
            })
            .collect();
        keys.extend(
            cat.sequences_all()
                .iter()
                .filter(|(_, d)| owns(d.owner.as_deref()))
                .map(|(k, _)| k.clone()),
        );
        keys.extend(
            cat.functions()
                .values()
                .filter(|f| owns(f.owner.as_deref()))
                .map(|f| f.name.clone()),
        );
        keys.extend(
            cat.views_all()
                .keys()
                .filter(|k| owns(cat.object_owner(spg_storage::NonTableKind::View, k)))
                .cloned(),
        );
        for (kind, map) in [
            (
                spg_storage::NonTableKind::EnumType,
                cat.enum_types().keys().collect::<Vec<_>>(),
            ),
            (
                spg_storage::NonTableKind::CompositeType,
                cat.composite_types().keys().collect(),
            ),
            (
                spg_storage::NonTableKind::DomainType,
                cat.domain_types().keys().collect(),
            ),
        ] {
            keys.extend(
                map.into_iter()
                    .filter(|k| owns(cat.object_owner(kind, k)))
                    .cloned(),
            );
        }
        let schemas: alloc::collections::BTreeSet<&str> = keys
            .iter()
            .map(|k| spg_sql::namespace::schema_of(k))
            .collect();
        for schema in schemas {
            let schema = if schema.is_empty() { "public" } else { schema };
            self.require_schema_create_for(schema, Some(to))?;
        }
        let owns_schema = cat.user_schemas().iter().any(|s| owns(cat.schema_owner(s)));
        let roles = self.effective_users().effective_roles(to);
        if owns_schema
            && crate::acl::database_privs_of(cat, &roles) & spg_storage::priv_bits::CREATE == 0
        {
            let database = self.session_param("spg.database").unwrap_or("spg");
            return Err(EngineError::Raised {
                sqlstate: Cow::Borrowed("42501"),
                message: alloc::format!("permission denied for database {database}"),
            });
        }
        Ok(())
    }

    /// PostgreSQL's rule for both statements: the current role must hold
    /// `role`'s privileges, as a superuser always does.
    fn require_privileges_of(&self, role: &str, verb: &str, what: &str) -> Result<(), EngineError> {
        let held = self.is_superuser()
            || self
                .world
                .users
                .effective_roles(self.current_role())
                .iter()
                .any(|r| r.eq_ignore_ascii_case(role));
        if held {
            return Ok(());
        }
        Err(EngineError::Raised {
            sqlstate: Cow::Borrowed("42501"),
            message: alloc::format!(
                "permission denied to {verb} objects DETAIL: Only roles with privileges of role \
                 \"{role}\" may {verb} {what}."
            ),
        })
    }
}
