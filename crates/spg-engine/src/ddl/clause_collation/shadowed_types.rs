//! The user types a bare type name reaches ahead of the built-in type of
//! the same name: those in a schema the search path lists before an
//! explicit `pg_catalog`. PostgreSQL 18.6 searches `pg_catalog` where the
//! path lists it, and first only when the path does not, so with
//! `search_path = s, pg_catalog` a cast to `text` is a cast to `s.text`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, schema_of};
use spg_storage::{Catalog, TypeTablesMark};

use crate::Engine;
use crate::sync::Lock;

/// A session's answer to which built-in type names its search path
/// shadows. The schemas are read when the path or role changes; the names
/// are kept with a mark of the type tables they were read from and read
/// again only once those tables change.
#[derive(Debug, Default)]
pub(crate) struct TypePath {
    /// The schemas the path lists before an explicit `pg_catalog`, `$user`
    /// read as the role; empty when the path does not list it after any.
    ahead: Vec<String>,
    known: Lock<Option<(TypeTablesMark, Vec<(String, String)>)>>,
}

impl TypePath {
    /// The schemas a path lists before `pg_catalog`, as read by `role`.
    fn new(mut ahead: Vec<String>, role: &str) -> Self {
        for s in &mut ahead {
            if s == "$user" {
                *s = String::from(role);
            }
        }
        Self {
            ahead,
            known: Lock::new(None),
        }
    }

    /// The same path for an engine that answers as this session.
    pub(crate) fn copy(&self) -> Self {
        Self {
            ahead: self.ahead.clone(),
            known: Lock::new(self.known.lock().clone()),
        }
    }

    /// Read the shadowed names again at the next use.
    pub(crate) fn forget(&mut self) {
        self.known = Lock::new(None);
    }
}

/// Each built-in type name a user type of `cat` in one of the schemas
/// `ahead` shadows, with the schema the path finds it in first, and the
/// keyword type names of [`keyword_named_types`].
fn shadowed_types(cat: &Catalog, ahead: &[String]) -> Vec<(String, String)> {
    let mut keys: Vec<String> = Vec::new();
    keys.extend(cat.enum_types().keys().cloned());
    keys.extend(cat.composite_types().keys().cloned());
    keys.extend(cat.domain_types().keys().cloned());
    for def in cat.range_types().values() {
        keys.push(def.name.clone());
        keys.push(def.multirange.clone());
    }
    // a table's or view's row type is a type of the relation's name
    keys.extend(
        crate::system_catalog::row_types::row_types(cat)
            .into_iter()
            .map(|(k, ..)| k),
    );
    let mut out = keyword_named_types(cat);
    for schema in ahead {
        for key in &keys {
            let bare = bare_of(key);
            if schema_of(key) == schema
                && crate::conversions::regtype_name_to_oid(bare).is_some()
                && !out.iter().any(|(b, _)| b == bare)
            {
                out.push((String::from(bare), schema.clone()));
            }
        }
    }
    out
}

/// The keyword type names no built-in type is called (`float`, `dec`)
/// that a user type on `cat`'s search path is, each with the first schema
/// holding one wherever the path lists it: written in quotes such a name
/// reaches only the user type, which the parser then writes with its
/// schema, as `float` without quotes names only the built-in.
fn keyword_named_types(cat: &Catalog) -> Vec<(String, String)> {
    cat.user_types_named(
        (spg_sql::keywords::keyword_types().iter().copied())
            .filter(|n| crate::system_catalog::builtin_type_oid(n).is_none()),
    )
}

impl Engine {
    /// This session's `search_path`, as the schemas a bare name is looked for in, in order.
    pub(crate) fn refresh_search_path(&mut self) {
        let role = String::from(self.current_role());
        let (path, slot) = self.search_path_for(&role);
        let raw = self.session_param("search_path");
        let ahead = crate::eval::functions::user_first::ahead_of_catalog(raw);
        let type_path = TypePath::new(ahead, &role);
        // `$user` read as the role here too, as the type path reads it
        let ahead = type_path.ahead.clone();
        self.sess_mut().type_path = type_path;
        self.sess_mut().path_role = role;
        self.update_session_names(|n| {
            (n.search_path, n.temp_slot, n.before_catalog) = (path, slot, ahead)
        });
    }

    /// `f` of the built-in type names the session's search path shadows
    /// with a user type, each with the schema it is found in; read from
    /// the catalog again only after its type tables changed.
    pub(crate) fn with_shadowed_types<R>(&self, f: impl FnOnce(&[(String, String)]) -> R) -> R {
        let path = &self.sess().type_path;
        let cat = self.active_catalog();
        // not marked: a mark held makes each later DDL copy the oid map
        if path.ahead.is_empty() {
            return f(&keyword_named_types(cat));
        }
        let mut known = path.known.lock();
        match &*known {
            Some((mark, names)) if cat.type_tables_unchanged(mark) => f(names),
            _ => {
                let names = shadowed_types(cat, &path.ahead);
                let out = f(&names);
                *known = Some((cat.type_tables_mark(), names));
                out
            }
        }
    }

    /// The shadowed type names a statement parsed now reads its bare type
    /// names by; none for one a release before 9.2.0 logged, which read
    /// every bare built-in name as the built-in.
    pub(crate) fn parse_types(&self) -> Vec<(String, String)> {
        if self.sess().older_release_statement {
            return Vec::new();
        }
        self.with_shadowed_types(<[_]>::to_vec)
    }

    /// Whether the session's search path puts a user type ahead of the
    /// built-in of its name, so a bare type name reads otherwise than the
    /// default path reads it; a parse made under one path is then no
    /// answer for the same text under another.
    pub fn path_shadows_a_type(&self) -> bool {
        self.with_shadowed_types(|names| !names.is_empty())
    }
}
