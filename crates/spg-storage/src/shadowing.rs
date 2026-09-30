//! A statement-local name (a CTE) hides every relation of that name.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Catalog;

impl Catalog {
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
