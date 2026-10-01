//! `ALTER ROLE … RENAME TO`. The role keeps its oid; every owner, grant,
//! policy, membership and per-role setting that named
//! it names the new name (`Catalog::rename_role_references`).

use alloc::format;

use crate::{Engine, EngineError};

fn refused(msg: alloc::string::String) -> EngineError {
    EngineError::Unsupported(msg)
}

impl Engine {
    pub(crate) fn rename_role(&mut self, old: &str, new: &str) -> Result<(), EngineError> {
        self.check_drop_role()?;
        if !self.role_exists(old) {
            return Err(refused(format!("role \"{old}\" does not exist")));
        }
        if old == self.session_user() {
            return Err(refused("session user cannot be renamed".into()));
        }
        if old == self.current_role() {
            return Err(refused("current user cannot be renamed".into()));
        }
        if new.starts_with("pg_") {
            return Err(refused(format!(
                "role name \"{new}\" is reserved DETAIL: Role names starting with \"pg_\" are reserved."
            )));
        }
        if self.role_exists(new) {
            return Err(refused(format!("role \"{new}\" already exists")));
        }
        self.role_ddl_users_mut()
            .rename(old, new)
            .map_err(|_| refused(format!("cannot rename role \"{old}\"")))?;
        self.active_catalog_mut().rename_role_references(old, new);
        Ok(())
    }
}
