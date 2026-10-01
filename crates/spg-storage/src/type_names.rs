//! A table, view, materialized view or sequence shares one namespace with
//! the types: PostgreSQL gives the relation a row type of its own name.

use crate::{Catalog, StorageError};

impl Catalog {
    /// Whether a relation may be created as, or renamed to, `key`. A
    /// composite type is a relation itself; an enum or a domain is a type
    /// the relation's row type would meet. `hint` adds PostgreSQL's hint,
    /// which it gives on creation only.
    pub(crate) fn relation_name_free(&self, key: &str, hint: bool) -> Result<(), StorageError> {
        let name = spg_sql::namespace::bare_of(key).into();
        if self.composite_types().contains_key(key) {
            return Err(StorageError::DuplicateTable { name });
        }
        if self.enum_types().contains_key(key) || self.domain_types().contains_key(key) {
            return Err(StorageError::DuplicateType { name, hint });
        }
        Ok(())
    }
}
