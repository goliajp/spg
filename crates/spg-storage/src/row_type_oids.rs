//! The oids of a table's or view's row type and of its array type.
//! PostgreSQL gives every relation a composite type of the same name with
//! an oid of its own (`pg_class.reltype`, which `pg_type.typrelid` points
//! back from) and an array type of it (`_t`); both are numbered with the
//! relation, the array first, and follow its key through renames. The
//! array is numbered by the relation's key, as a user type's array is by
//! the type's.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Catalog;
use crate::oids::OidClass;

impl Catalog {
    /// Number the array type and the row type of the relation keyed
    /// `key`, on the process's counter when the relation is `transient`.
    pub(crate) fn number_row_type(&mut self, key: &str, transient: bool) {
        for class in [OidClass::ArrayType, OidClass::RowType] {
            if transient {
                self.assign_transient_oid(class, key);
            } else {
                self.assign_relation_oid(class, key);
            }
        }
    }

    pub(crate) fn move_row_type(&mut self, old: &str, new: &str) {
        self.move_oid(OidClass::ArrayType, old, new);
        self.move_oid(OidClass::RowType, old, new);
    }

    pub(crate) fn forget_row_type(&mut self, key: &str) {
        self.forget_oid(OidClass::ArrayType, key);
        self.forget_oid(OidClass::RowType, key);
    }

    /// The oid of the row type of the relation keyed `key`.
    #[must_use]
    pub fn row_type_oid(&self, key: &str) -> Option<u32> {
        self.oid_of(OidClass::RowType, key)
    }

    /// Give the relations of an image written before row types were
    /// numbered theirs, in the order of the relations' own oids, so the
    /// same image numbers them the same way; `true` when any was missing.
    pub fn number_missing_row_types(&mut self) -> bool {
        let mut missing: Vec<(u32, String)> = self
            .table_names()
            .into_iter()
            .filter_map(|k| Some((self.oid_of(OidClass::Table, &k)?, k)))
            .chain(
                (self.views.keys())
                    .filter_map(|k| Some((self.oid_of(OidClass::View, k)?, k.clone()))),
            )
            .filter(|(_, k)| self.row_type_oid(k).is_none())
            .collect();
        missing.sort();
        for (oid, key) in &missing {
            let transient = *oid >= crate::oids::TRANSIENT_OID_FLOOR;
            self.number_row_type(key, transient);
        }
        !missing.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use crate::oids::OidClass;
    use crate::{Catalog, ColumnSchema, DataType, TableSchema};

    fn table(c: &mut Catalog, name: &str) {
        let cols = alloc::vec![ColumnSchema::new("a", DataType::Int, true)];
        c.create_table(TableSchema::new(name, cols)).unwrap();
    }

    #[test]
    fn a_row_type_has_an_oid_of_its_own_and_follows_its_relation() {
        let mut c = Catalog::new();
        table(&mut c, "t1");
        table(&mut c, "t2");
        let (rel, ty) = (
            c.oid_of(OidClass::Table, "t1").unwrap(),
            c.row_type_oid("t1").unwrap(),
        );
        assert_ne!(rel, ty);
        // relation, array, row type, as PostgreSQL numbers them
        assert_eq!(c.array_type_oid("t1"), Some(rel + 1));
        assert_eq!(ty, rel + 2);
        assert_ne!(c.row_type_oid("t2"), c.row_type_oid("t1"));
        c.rename_table("t1", "t3").unwrap();
        assert_eq!(c.row_type_oid("t3"), Some(ty));
        assert_eq!(c.array_type_oid("t3"), Some(rel + 1));
        assert_eq!(c.array_type_oid("t1"), None);
        assert_eq!(c.row_type_oid("t1"), None);
        assert!(c.drop_table_by_key("t3"));
        assert_eq!(c.object_for_oid(OidClass::RowType, ty), None);
        assert_eq!(c.object_for_oid(OidClass::ArrayType, rel + 1), None);
        let view = crate::ViewDef {
            name: String::from("v"),
            columns: Vec::new(),
            body: String::from("SELECT 1 AS a"),
            check_option: 0,
            older_release: false,
            mysql_made: false,
        };
        c.create_view(view, false, false).unwrap();
        let ty = c.row_type_oid("v").unwrap();
        c.rename_view("v", "w").unwrap();
        assert_eq!(c.row_type_oid("w"), Some(ty));
        let arr = c.array_type_oid("w").unwrap();
        assert!(c.drop_view("w"));
        assert_eq!(c.object_for_oid(OidClass::RowType, ty), None);
        assert_eq!(c.object_for_oid(OidClass::ArrayType, arr), None);
    }

    #[test]
    fn an_old_image_numbers_its_row_types_the_same_way_every_time() {
        let mut c = Catalog::new();
        for t in ["tb", "ta", "tc"] {
            table(&mut c, t);
        }
        for t in ["ta", "tb", "tc"] {
            c.forget_oid(OidClass::RowType, t);
        }
        let mut again = c.clone();
        assert!(c.number_missing_row_types());
        assert!(again.number_missing_row_types());
        assert!(!c.number_missing_row_types(), "only what is missing");
        let numbered = |c: &Catalog| -> Vec<(String, Option<u32>)> {
            ["ta", "tb", "tc"]
                .into_iter()
                .map(|t| (String::from(t), c.row_type_oid(t)))
                .collect()
        };
        assert_eq!(numbered(&c), numbered(&again));
        // in the order the relations were numbered: tb first
        assert!(c.row_type_oid("tb") < c.row_type_oid("ta"));
        let mut all: Vec<u32> = c.oids.values().copied().collect();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n, "no two objects share an oid");
    }
}
