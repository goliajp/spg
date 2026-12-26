//! A table, view, materialized view or sequence shares one namespace with
//! the types: PostgreSQL gives the relation a row type of its own name.

use crate::{Catalog, StorageError};

impl Catalog {
    /// Refuse a name a statement's own tables take.
    pub(crate) fn not_a_statements_name(key: &str) -> Result<(), StorageError> {
        let given = crate::temp_slots::given_name(key);
        if spg_sql::namespace::is_statement_name(given) {
            return Err(StorageError::InvalidName { name: given.into() });
        }
        Ok(())
    }

    /// Whether a relation may be created as, or renamed to, `key`: no name a
    /// statement's own tables take, and free of types. A
    /// composite type is a relation itself; an enum or a domain is a type
    /// the relation's row type would meet. `hint` adds PostgreSQL's hint,
    /// which it gives on creation only.
    pub(crate) fn relation_name_free(&self, key: &str, hint: bool) -> Result<(), StorageError> {
        Self::not_a_statements_name(key)?;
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

#[cfg(test)]
mod tests {
    use crate::{Catalog, ColumnSchema, DataType, EnumDef, StorageError, TableSchema};

    fn table(name: &str) -> TableSchema {
        TableSchema::new(
            name,
            alloc::vec![ColumnSchema::new("a", DataType::Int, true)],
        )
    }

    #[test]
    fn a_table_meets_a_type_of_its_name() {
        let mut c = Catalog::default();
        let e = EnumDef {
            name: "e".into(),
            labels: alloc::vec!["a".into()],
        };
        c.create_enum_type(e).unwrap();
        let refused = c.create_table(table("e"));
        assert!(
            matches!(refused, Err(StorageError::DuplicateType { hint: true, .. })),
            "{refused:?}"
        );
    }

    /// An image an older release wrote may hold both; it must still open.
    #[test]
    fn an_image_holding_a_table_and_a_type_of_one_name_loads() {
        let mut c = Catalog::default();
        c.create_table(table("e")).unwrap();
        let e = EnumDef {
            name: "e".into(),
            labels: alloc::vec!["a".into()],
        };
        c.create_enum_type(e).unwrap();
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert!(back.get_by_key("e").is_some() && back.enum_types().contains_key("e"));
    }
}
