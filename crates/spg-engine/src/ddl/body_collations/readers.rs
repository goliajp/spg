//! The routines whose SQL-standard body reads a relation or calls a
//! function. PostgreSQL 18.6 records those dependencies when the routine
//! is made, so a DROP of the relation or function is refused while one
//! reads or calls it, CASCADE takes the routine with what depends on it,
//! and a temporary table takes them at the end of its session.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BodyForm, Statement};
use spg_sql::namespace::{bare_of, schema_of, written_key};
use spg_storage::{Catalog, FunctionDef};

use super::scope::reads_relation;
use crate::Engine;

/// The routines in `cat` with a SQL-standard body of `LANGUAGE sql`.
fn standard(cat: &Catalog) -> impl Iterator<Item = (&String, &FunctionDef)> {
    (cat.functions().iter())
        .filter(|(_, f)| f.language.eq_ignore_ascii_case("sql"))
        .filter(|(_, f)| f.body_form.is_some_and(BodyForm::is_standard))
}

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
    standard(cat).filter(move |(_, f)| reads(f))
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

    /// Each other routine whose SQL-standard body calls function `fkey`,
    /// the first made first: its key, and how a dependency line names it.
    pub(in crate::ddl) fn routines_calling(&self, fkey: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let calls = |f: &FunctionDef| {
            let Ok(stmts) = spg_sql::parser::parse_stored_statements(&f.body) else {
                return false;
            };
            let mut hit = false;
            for s in &stmts {
                if let Statement::Select(sel) = s {
                    crate::statement_calls::each(sel, &mut |name, args| {
                        hit |= self.call_resolves_to(name, args, fkey);
                    });
                }
            }
            hit
        };
        let mut out: Vec<(String, String)> = standard(cat)
            .filter(|(k, f)| *k != fkey && cat.in_current_database(k) && calls(f))
            .map(|(k, f)| (k.clone(), shown(cat, f)))
            .collect();
        out.sort_by_key(|(k, _)| cat.oid_of(spg_storage::OidClass::Function, k));
        out
    }

    /// A session's temporary tables, `prefix` before each name, gone with
    /// it, and the routines whose bodies read them with what depends on
    /// those, as DROP … CASCADE takes them. The committed catalog is the
    /// one changed, whatever transaction the session in hand has open.
    pub(crate) fn drop_session_tables(&mut self, prefix: &str, owned: Vec<String>) {
        let tx = self.current_tx.take();
        for logical in owned {
            let mangled = alloc::format!("{prefix}{logical}");
            let cat = &self.world.catalog;
            let routines: Vec<String> = reading(cat, &mangled).map(|(k, _)| k.clone()).collect();
            let mut seen = routines.clone();
            for f in routines {
                let deps = self.function_dependents(&f, &mut seen);
                // each dependent was found a moment ago in this catalog, so
                // none of the drops can miss it
                let _ = self.take_routine(&f, deps);
            }
            self.world.catalog.drop_table(&mangled);
        }
        self.current_tx = tx;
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
