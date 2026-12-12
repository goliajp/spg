//! The routines whose SQL-standard body reads a relation or calls a
//! function. PostgreSQL 18.6 records those dependencies when the routine
//! is made, so a DROP of the relation or function is refused while one
//! reads or calls it, CASCADE takes the routine with what depends on it,
//! and a temporary table takes them at the end of its session.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, schema_of, written_key};
use spg_storage::{Catalog, FunctionDef};

use super::BodyIndex;
use crate::Engine;
use crate::ddl::function_deps::{Dependent, Walk};

impl Engine {
    /// Each routine whose SQL-standard body reads relation `key`: its key,
    /// and how a dependency line names it. A body holds each relation as
    /// bound when it was made, so a name in it is compared as written,
    /// never along the search path.
    pub(in crate::ddl) fn routines_reading(
        &self,
        key: &str,
        bodies: &BodyIndex,
    ) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let wanted = written_key(key);
        (bodies
            .reading(cat, &|name| written_key(name) == wanted)
            .into_iter())
        .map(|k| {
            let shown = routine_shown(cat, &cat.functions()[&k]);
            (k, shown)
        })
        .collect()
    }

    /// Each routine depending on relation `key` itself: its body reads the
    /// relation, or reads a column of a parameter of its row type, which
    /// PostgreSQL 18.6 records as a dependency on the relation's column,
    /// listed with what reads the relation, not with the uses of its type.
    pub(in crate::ddl) fn routines_on_relation(
        &self,
        key: &str,
        bodies: &BodyIndex,
    ) -> Vec<String> {
        let cat = self.active_catalog();
        let mut out: Vec<String> = (self.routines_reading(key, bodies).into_iter())
            .map(|(f, _)| f)
            .collect();
        for f in bodies.reading_fields(cat, &spg_sql::namespace::display_key(key)) {
            if !out.contains(&f) {
                out.push(f);
            }
        }
        out
    }

    /// Each other routine whose SQL-standard body calls function `fkey`,
    /// the first made first: its key, and how a dependency line names it.
    pub(in crate::ddl) fn routines_calling(
        &self,
        fkey: &str,
        bodies: &BodyIndex,
    ) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let reaches = |name: &str, args: &[spg_sql::ast::Expr]| {
            crate::ddl::function_deps::call_reaches_written(cat, name, args, &[], fkey)
        };
        let mut out: Vec<(String, String)> = (bodies.calling(cat, fkey, &reaches).into_iter())
            .map(|k| {
                let shown = routine_shown(cat, &cat.functions()[&k]);
                (k, shown)
            })
            .collect();
        out.sort_by_key(|(k, _)| cat.oid_of(spg_storage::OidClass::Function, k));
        out
    }

    /// Each routine whose SQL-standard body holds a value of user type
    /// `key`: a cast to it, or a literal passed for a parameter of it, a
    /// domain's holding its base types too. PostgreSQL 18.6 records the
    /// body's dependency on those types. Its key, and whether the value is
    /// an array of the type.
    pub(crate) fn routines_using_type(&self, key: &str, bodies: &BodyIndex) -> Vec<(String, bool)> {
        let cat = self.active_catalog();
        let mut out = bodies.using_type(cat, key);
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
        let reading = BodyIndex::everywhere(cat).reading(cat, &named);
        let routines: Vec<Dependent> = reading.into_iter().map(Dependent::Routine).collect();
        let mut walk = Walk::named(BodyIndex::of(cat), routines.iter().cloned());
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
/// path reaches it by its bare name: a built-in of the same signature, an
/// aggregate too, comes first unless the path lists the schema ahead of
/// `pg_catalog`, so a `public.lower(text)` or `public.max(integer)` is
/// shown with its schema.
pub(crate) fn routine_shown(cat: &Catalog, f: &FunctionDef) -> String {
    let kind = if crate::procedure::is_procedure(f) {
        "procedure"
    } else {
        "function"
    };
    let bare = bare_of(&f.name);
    let types = spg_storage::signature::identity_types(&f.args_repr);
    let ahead =
        (cat.schemas_before_catalog().iter()).any(|s| s.eq_ignore_ascii_case(schema_of(&f.name)));
    let hidden = |oid: i64| {
        cat.builtin_hidden(
            spg_storage::OidClass::Function,
            u32::try_from(oid).expect("a built-in oid fits in u32"),
        )
    };
    let builtin = crate::system_catalog::builtin_routine(bare, Some(&types));
    let builtin_first = !ahead && matches!(builtin, Ok(Some((oid, _))) if !hidden(oid));
    let name = if !builtin_first && cat.functions_on_path(bare).iter().any(|g| g.name == f.name) {
        String::from(bare)
    } else {
        alloc::format!("{}.{bare}", schema_of(&f.name))
    };
    let args = crate::system_catalog::canonical_arg_types(&f.args_repr);
    alloc::format!("{kind} {name}({args})")
}
