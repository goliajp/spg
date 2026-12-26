//! The tables a statement makes for its own run, and the names they take:
//! a statement-local name (a CTE) hides every relation of that name.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, StorageError, TableSchema};

/// The catalog a statement makes a table of its own in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MadeIn {
    /// A copy the statement throws away: the table has the name it is
    /// written by.
    Scratch,
    /// The one the statement writes, a transaction's copy or the database
    /// itself. What is made and dropped there still counts as changed at
    /// COMMIT, so the table is keyed by a name no relation can have.
    Written,
}

impl Catalog {
    /// A table that lives for one statement — a CTE's rows, a catalog
    /// view materialised for a query. It takes a number from the
    /// process's own counter, not the catalog's: the statement is not
    /// replayed as SQL on recovery, so a number taken from the catalog
    /// would move every number handed out after it.
    ///
    /// Keyed inside the session's database, where the name resolves.
    pub fn create_statement_table(
        &mut self,
        mut schema: TableSchema,
        place: MadeIn,
    ) -> Result<(), StorageError> {
        debug_assert!(
            place == MadeIn::Scratch || spg_sql::namespace::is_statement_name(&schema.name),
            "{:?} is a name a relation can have",
            schema.name
        );
        schema.name = self.in_this_database(&schema.name).into_owned();
        self.create_table_in(schema, true)
    }

    /// Remove every relation a bare `name` reaches — one in each schema on
    /// the search path, and the one keyed by the name itself — so a table then created under `name`
    /// is what the name reads as. Only for a statement's own copy of the
    /// catalog: removing just the first match left a later schema's
    /// namesake answering in its place.
    pub fn clear_name_for_statement(&mut self, name: &str) {
        let names = self.names();
        let mut keys: Vec<String> = Vec::new();
        for schema in names.search_path.iter() {
            let key = spg_sql::namespace::qualified_key(schema, name);
            keys.push(self.in_this_database(&key).into_owned());
        }
        keys.push(self.in_this_database(name).into_owned());
        for key in &keys {
            self.drop_table_by_key(key);
            if self.views.contains_key(key) {
                self.drop_view(key);
            }
            if self.sequences.contains_key(key) {
                self.drop_sequence(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use super::MadeIn;
    use crate::{Catalog, StorageError, TableSchema};

    fn make(name: &str, place: MadeIn) -> Catalog {
        let mut c = Catalog::new();
        let schema = TableSchema::new(name, alloc::vec::Vec::new());
        c.create_statement_table(schema, place).unwrap();
        c
    }

    #[test]
    fn a_table_made_where_the_statement_writes_has_a_name_of_its_own() {
        let key = spg_sql::namespace::statement_name("with", "b");
        let c = make(&key, MadeIn::Written);
        assert!(c.get(&key).is_some() && c.get("b").is_none());
        // no listing shows it
        assert_eq!(c.visible_relation_keys(), [""; 0]);
        assert!(make("b", MadeIn::Scratch).get("b").is_some());
    }

    #[test]
    fn no_relation_takes_the_name_of_a_statements_table() {
        let name = spg_sql::namespace::statement_name("with", "b");
        let refused = |r: Result<(), StorageError>| {
            let text = r.unwrap_err().to_string();
            assert_eq!(text, "invalid name \"__spg_\\u{1}with\\u{1}b\"");
        };
        let table = |n: &str| TableSchema::new(n, alloc::vec::Vec::new());
        let mut c = Catalog::new();
        c.create_table(table("t")).unwrap();
        for key in [
            name.clone(),
            spg_sql::namespace::qualified_key("s2", &name),
            spg_sql::namespace::database_key("db", "public", &name),
            alloc::format!("{}3__{name}", Catalog::TEMP_NAME_MARKER),
        ] {
            refused(c.create_table(table(&key)));
            refused(c.rename_table("t", &key));
        }
        // a dot in it is no schema's
        let dotted = c.create_table(table(&alloc::format!("{name}.c")));
        assert!(matches!(dotted, Err(StorageError::InvalidName { name: n }) if n.ends_with("b.c")));
        // only the whole prefix is kept back
        for free in ["\u{1}b", "x\u{1}b", "__spg_with"] {
            c.create_table(table(free)).unwrap();
        }
    }

    #[test]
    #[should_panic(expected = "is a name a relation can have")]
    fn a_written_name_is_refused_where_the_statement_writes() {
        make("b", MadeIn::Written);
    }
}
