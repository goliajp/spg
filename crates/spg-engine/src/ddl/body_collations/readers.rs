//! The routines whose SQL-standard body reads a relation. PostgreSQL 18.6
//! records that dependency when the routine is made, so a DROP of the
//! relation is refused while one reads it, CASCADE takes the routine, and
//! a temporary table takes it at the end of its session.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::BodyForm;
use spg_sql::namespace::{bare_of, schema_of, written_key};
use spg_storage::{Catalog, FunctionDef};

use super::scope::reads_relation;
use crate::Engine;

/// The keys of the routines in `cat` whose SQL-standard body reads relation
/// `key`. A body holds each relation as bound when it was made, so a name
/// in it is compared as written, never along the search path.
fn reading<'c>(cat: &'c Catalog, key: &str) -> impl Iterator<Item = (&'c String, &'c FunctionDef)> {
    let wanted = written_key(key);
    let names_key = move |name: &str| written_key(name) == wanted;
    let reads = move |f: &FunctionDef| {
        spg_sql::parser::parse_stored_statements(&f.body)
            .is_ok_and(|mut stmts| stmts.iter_mut().any(|s| reads_relation(s, &names_key)))
    };
    (cat.functions().iter())
        .filter(|(_, f)| f.language.eq_ignore_ascii_case("sql"))
        .filter(move |(_, f)| f.body_form.is_some_and(BodyForm::is_standard) && reads(f))
}

impl Engine {
    /// Each routine whose SQL-standard body reads relation `key`: its key,
    /// and how a dependency line names it.
    pub(in crate::ddl) fn routines_reading(&self, key: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        reading(cat, key)
            .filter(|(k, _)| cat.in_current_database(k))
            .map(|(k, f)| (k.clone(), shown(cat, f)))
            .collect()
    }

    /// A session's temporary tables, `prefix` before each name, gone with
    /// it, and the routines whose bodies read them.
    pub(crate) fn drop_session_tables(&mut self, prefix: &str, owned: Vec<String>) {
        for logical in owned {
            let mangled = alloc::format!("{prefix}{logical}");
            let cat = &self.world.catalog;
            let routines: Vec<String> = reading(cat, &mangled).map(|(k, _)| k.clone()).collect();
            for f in routines {
                self.world.catalog.drop_function_by_key(&f);
            }
            self.world.catalog.drop_table(&mangled);
        }
    }
}

/// `function f(integer)`, or `procedure p()`, with its schema unless the
/// path reaches it by its bare name.
fn shown(cat: &Catalog, f: &FunctionDef) -> String {
    let kind = if crate::procedure::is_procedure(f) {
        "procedure"
    } else {
        "function"
    };
    let bare = bare_of(&f.name);
    let name = if cat.functions_on_path(bare).iter().any(|g| g.name == f.name) {
        String::from(bare)
    } else {
        alloc::format!("{}.{bare}", schema_of(&f.name))
    };
    let args = crate::system_catalog::canonical_arg_types(&f.args_repr);
    alloc::format!("{kind} {name}({args})")
}
