//! The routines whose SQL-standard body reads a relation or calls a
//! function. PostgreSQL 18.6 records those dependencies when the routine
//! is made, so a DROP of the relation or function is refused while one
//! reads or calls it, CASCADE takes the routine with what depends on it,
//! and a temporary table takes them at the end of its session.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::BodyForm;
use spg_sql::namespace::{bare_of, schema_of, written_key};
use spg_storage::{Catalog, FunctionDef};

use super::scope::reads_relation;
use crate::Engine;
use crate::ddl::function_deps::{Dependent, Walk};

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
    reading_any(cat, move |name| written_key(name) == wanted)
}

/// The routines in `cat` whose SQL-standard body reads a relation `named`
/// picks out.
fn reading_any<'c>(
    cat: &'c Catalog,
    named: impl Fn(&str) -> bool + 'c,
) -> impl Iterator<Item = (&'c String, &'c FunctionDef)> {
    let reads = move |f: &FunctionDef| {
        spg_sql::parser::parse_stored_statements(&f.body)
            .is_ok_and(|mut stmts| stmts.iter_mut().any(|s| reads_relation(s, &named)))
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
            .map(|(k, f)| (k.clone(), routine_shown(cat, f)))
            .collect()
    }

    /// Each other routine whose SQL-standard body calls function `fkey`,
    /// the first made first: its key, and how a dependency line names it.
    pub(in crate::ddl) fn routines_calling(&self, fkey: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let calls = |f: &FunctionDef| {
            let Ok(mut stmts) = spg_sql::parser::parse_stored_statements(&f.body) else {
                return false;
            };
            let mut hit = false;
            for s in &mut stmts {
                crate::statement_calls::each_in_statement(s, &mut |name, args| {
                    hit |= self.call_resolves_to(name, args, fkey);
                });
            }
            hit
        };
        let mut out: Vec<(String, String)> = standard(cat)
            .filter(|(k, f)| *k != fkey && cat.in_current_database(k) && calls(f))
            .map(|(k, f)| (k.clone(), routine_shown(cat, f)))
            .collect();
        out.sort_by_key(|(k, _)| cat.oid_of(spg_storage::OidClass::Function, k));
        out
    }

    /// A session's temporary tables, `prefix` before each name, gone with
    /// it, and the routines whose bodies read a temporary relation of the
    /// session with what depends on those, as DROP … CASCADE takes them.
    /// The committed catalog is the one changed, whatever transaction the
    /// session in hand has open.
    pub(crate) fn drop_session_tables(&mut self, prefix: &str, owned: Vec<String>) {
        let tx = self.current_tx.take();
        self.drop_routines_reading(|name| bare_of(&written_key(name)).starts_with(prefix));
        for logical in owned {
            let mangled = alloc::format!("{prefix}{logical}");
            self.world.catalog.drop_table(&mangled);
        }
        self.current_tx = tx;
    }

    /// Once every session of a run has ended, the routines bound to a
    /// temporary relation of a session not open here, with what depends on
    /// them. Recovery from a checkpoint taken while such a session was open
    /// finds the routines in the image, and neither the temporary table,
    /// which no image holds, nor the session in the log after it, so the
    /// session's end took nothing.
    pub fn drop_routines_of_ended_sessions(&mut self) {
        let mut open: Vec<String> = (self.shared.temp_numbers.lock().values())
            .map(|n| Self::temp_prefix_for(*n))
            .collect();
        open.push(Self::temp_prefix_for(0));
        let tx = self.current_tx.take();
        self.drop_routines_reading(|name| {
            let bare = written_key(name);
            let bare = bare_of(&bare);
            bare.starts_with(spg_storage::Catalog::TEMP_NAME_MARKER)
                && !open.iter().any(|p| bare.starts_with(p.as_str()))
        });
        self.current_tx = tx;
    }

    /// The routines whose body reads a relation `named` picks out, and what
    /// depends on them, from the committed catalog.
    fn drop_routines_reading(&mut self, named: impl Fn(&str) -> bool) {
        let cat = &self.world.catalog;
        let routines: Vec<Dependent> = (reading_any(cat, named))
            .map(|(k, _)| Dependent::Routine(k.clone()))
            .collect();
        let mut walk = Walk::named(routines.iter().cloned());
        for d in &routines {
            let on = self.dependent_shown(d);
            self.walk_from(d, &on, &mut walk);
        }
        let mut deps = walk.into_deps();
        deps.extend(routines);
        // the walk finds each dependent once, in this very catalog, and no
        // drop it makes checks a privilege, so none can fail
        self.take_dependents(deps)
            .expect("a dependent the walk found in this catalog");
    }
}

/// `function f(integer)`, or `procedure p()`, with its schema unless the
/// path reaches it by its bare name.
pub(crate) fn routine_shown(cat: &Catalog, f: &FunctionDef) -> String {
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
