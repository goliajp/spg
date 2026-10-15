//! A publication's owner: the role that created it, or the one `ALTER
//! PUBLICATION … OWNER TO` gave it to. Only the owner may alter, rename
//! or drop it, as on PostgreSQL.

use alloc::string::String;

use spg_storage::NonTableKind;

use crate::{Engine, EngineError};

fn missing(name: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!("publication \"{name}\" does not exist"))
}

impl Engine {
    /// The role creating publication `name` owns it.
    pub(crate) fn note_publication_owner(&mut self, name: &str) {
        let role = String::from(self.current_role());
        self.active_catalog_mut()
            .set_object_owner(NonTableKind::Publication, name, &role);
    }

    /// Refuse a role that does not own publication `name`.
    pub(crate) fn require_publication_owner(&self, name: &str) -> Result<(), EngineError> {
        if !self.publications().contains(name) {
            return Err(missing(name));
        }
        let owner = self
            .active_catalog()
            .object_owner(NonTableKind::Publication, name);
        self.require_owner(owner, || alloc::format!("publication {name}"))
    }

    /// `ALTER PUBLICATION name OWNER TO role`: a role other than a superuser
    /// gives it only to a role it can become that may create in the
    /// database, and one of all tables only to a superuser.
    pub(crate) fn set_publication_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let all_tables = matches!(
            self.publications().get(name),
            Some(spg_sql::ast::PublicationScope::AllTables)
        );
        self.require_can_set_role(role)?;
        let roles = self.effective_users().effective_roles(role);
        if !self.is_superuser() && self.database_privs(&roles) & spg_storage::priv_bits::CREATE == 0
        {
            let database = self.session_param("spg.database").unwrap_or("spg");
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied for database {database}"
            )));
        }
        if all_tables && !self.is_superuser() && !self.role_is_superuser(role) {
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied to change owner of publication \"{name}\"\n\
                 HINT:  The owner of a FOR ALL TABLES publication must be a superuser."
            )));
        }
        self.active_catalog_mut()
            .set_object_owner(NonTableKind::Publication, name, role);
        Ok(())
    }

    /// `ALTER PUBLICATION name RENAME TO new_name`.
    pub(crate) fn rename_publication(
        &mut self,
        name: &str,
        new_name: &str,
    ) -> Result<(), EngineError> {
        if self.publications().contains(new_name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "publication \"{new_name}\" already exists"
            )));
        }
        if !self.world.publications.rename(name, new_name) {
            return Err(missing(name));
        }
        let cat = self.active_catalog_mut();
        let owner = cat
            .object_owner(NonTableKind::Publication, name)
            .map(String::from);
        cat.clear_object_owner(NonTableKind::Publication, name);
        if let Some(owner) = owner {
            cat.set_object_owner(NonTableKind::Publication, new_name, &owner);
        }
        Ok(())
    }
}
