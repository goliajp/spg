//! `ALTER ROLE … RENAME TO`: the role's record, oid and all, under its new
//! name, and every membership naming it.

use alloc::string::String;

use super::{UserError, UserStore};

impl UserStore {
    pub fn rename(&mut self, old: &str, new: &str) -> Result<(), UserError> {
        if self.users.contains_key(new) {
            return Err(UserError::Exists);
        }
        let rec = self.users.remove(old).ok_or(UserError::NotFound)?;
        self.users.insert(String::from(new), rec);
        if let Some(of) = self.memberships.remove(old) {
            self.memberships.insert(String::from(new), of);
        }
        for of in self.memberships.values_mut() {
            if of.remove(old) {
                of.insert(String::from(new));
            }
        }
        Ok(())
    }
}
