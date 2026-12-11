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
    /// The path lists the session's temporary schema after `pg_catalog`;
    /// otherwise it comes first, or where the path lists it ahead.
    temp_after_catalog: bool,
    /// Which path this is: a new number each time the session reads its path.
    pub(crate) generation: u64,
    known: Lock<Option<Known>>,
}

/// The names the paths routines ran under by their own `SET search_path`
/// shadow, the latest last. Kept for every session: such a body runs in a
/// copy of the caller's session, which ends with the call. A catalog's
/// type tables are its own, so another engine's entry never matches; each
/// entry is of the database its session was in.
static OVERRIDDEN: Lock<Vec<(Option<String>, Known)>> = Lock::new(Vec::new());

/// How many paths [`OVERRIDDEN`] keeps.
const OVERRIDDEN_KEPT: usize = 8;

/// The names a path shadows, with what they were read from: the type
/// tables and the schemas ahead of `pg_catalog` the role could use.
type Known = (TypeTablesMark, Vec<String>, Vec<(String, String)>);

static GENERATION: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

/// A number that moves each time any session reads its search path.
pub(crate) fn path_generation() -> u64 {
    GENERATION.load(core::sync::atomic::Ordering::Relaxed)
}

impl TypePath {
    /// The schemas a path lists before `pg_catalog`, as read by `role`.
    fn new(mut ahead: Vec<String>, role: &str, temp_after_catalog: bool) -> Self {
        for s in &mut ahead {
            if s == "$user" {
                *s = String::from(role);
            }
        }
        let generation = GENERATION.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        Self {
            ahead,
            temp_after_catalog,
            generation,
            known: Lock::new(None),
        }
    }

    /// The same path for an engine that answers as this session.
    pub(crate) fn copy(&self) -> Self {
        Self {
            ahead: self.ahead.clone(),
            temp_after_catalog: self.temp_after_catalog,
            generation: self.generation,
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
fn shadowed_types(cat: &Catalog, ahead: &[String], temp_first: bool) -> Vec<(String, String)> {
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
    // the session's own temporary relations, read as `pg_temp.<name>`
    let temp = |out: &mut Vec<(String, String)>| {
        let Some(own) = cat.temp_name_for("") else {
            return;
        };
        for key in &keys {
            let name = crate::sequence::names::logical_name(key);
            if crate::sequence::names::temp_prefix(key) == Some(own.as_str())
                && crate::conversions::regtype_name_to_oid(name).is_some()
                && !out.iter().any(|(b, _)| b == name)
            {
                out.push((String::from(name), String::from("pg_temp")));
            }
        }
    };
    let written_temp = ahead.iter().any(|s| s.eq_ignore_ascii_case("pg_temp"));
    if temp_first && !written_temp {
        temp(&mut out);
    }
    for schema in ahead {
        if schema.eq_ignore_ascii_case("pg_temp") {
            temp(&mut out);
            continue;
        }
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

/// Whether the search path `raw` lists `pg_temp` after `pg_catalog`, so a
/// temporary relation's row type comes after the built-in type of its name.
pub(crate) fn temp_types_after_catalog(raw: Option<&str>) -> bool {
    let ahead = crate::eval::functions::user_first::ahead_of_catalog(raw);
    let listed = crate::acl::schema_gate::path::entries(raw.unwrap_or_default());
    let pg_temp = |e: &String| e.eq_ignore_ascii_case("pg_temp");
    listed.iter().any(pg_temp) && !ahead.iter().any(pg_temp)
}

/// The built-in type names the search path `cat` reads by now shadows, as
/// [`Engine::parse_types`] lists them, for a routine body PostgreSQL 18.6
/// parses as it runs it: none on a path that lists no schema ahead of
/// `pg_catalog` and reaches no temporary relation first.
pub(crate) fn body_types(cat: &Catalog) -> Vec<(String, String)> {
    let ahead = cat.schemas_before_catalog();
    let temp_first = !cat.temp_types_after_catalog() && cat.temp_name_for("").is_some();
    if ahead.is_empty() && !temp_first {
        return keyword_named_types(cat);
    }
    shadowed_types(cat, &ahead, temp_first)
}

impl Engine {
    /// This session's `search_path`, as the schemas a bare name is looked for in, in order.
    pub(crate) fn refresh_search_path(&mut self) {
        let role = String::from(self.current_role());
        let (path, slot) = self.search_path_for(&role);
        let raw = self.session_param("search_path");
        let ahead = crate::eval::functions::user_first::ahead_of_catalog(raw);
        let after = temp_types_after_catalog(raw);
        let type_path = TypePath::new(ahead, &role, after);
        // `$user` read as the role here too, as the type path reads it
        let ahead = type_path.ahead.clone();
        self.sess_mut().type_path = type_path;
        self.sess_mut().path_role = role;
        self.update_session_names(|n| {
            (n.search_path, n.temp_slot, n.before_catalog) = (path, slot, ahead);
            n.temp_types_after_catalog = after;
        });
    }

    /// `f` of the built-in type names the session's search path shadows
    /// with a user type, each with the schema it is found in; read from
    /// the catalog again only after its type tables changed.
    pub(crate) fn with_shadowed_types<R>(&self, f: impl FnOnce(&[(String, String)]) -> R) -> R {
        let path = &self.sess().type_path;
        let cat = self.active_catalog();
        // not marked: a mark held makes each later DDL copy the oid map
        let temp = !path.temp_after_catalog && self.temp_relation_has_a_built_in_name();
        if path.ahead.is_empty() && !temp {
            return f(&keyword_named_types(cat));
        }
        // a schema the role may not use is not searched
        let usable = |s: &&String| self.path_schema_usable(s);
        let ahead: Vec<String> = path.ahead.iter().filter(usable).cloned().collect();
        let mut known = path.known.lock();
        match &*known {
            Some((mark, read, names)) if *read == ahead && cat.type_tables_unchanged(mark) => {
                f(names)
            }
            _ => {
                let names = shadowed_types(cat, &ahead, !path.temp_after_catalog);
                let out = f(&names);
                *known = Some((cat.type_tables_mark(), ahead, names));
                out
            }
        }
    }

    /// Whether a bare type name is looked for in `schema` of the path:
    /// the session's temporary schema, or one the role has USAGE on.
    fn path_schema_usable(&self, schema: &str) -> bool {
        schema.eq_ignore_ascii_case("pg_temp") || self.schema_usable(schema)
    }

    /// The shadowed type names a statement parsed now reads its bare type
    /// names by; none for one a release before 9.2.0 logged, which read
    /// every bare built-in name as the built-in.
    pub(crate) fn parse_types(&self) -> Vec<(String, String)> {
        if self.sess().older_release_statement {
            return Vec::new();
        }
        // a routine's own search path, which the session's type path does not follow
        if spg_storage::name_context::path_overridden() {
            return self.overridden_path_types();
        }
        self.with_shadowed_types(<[_]>::to_vec)
    }

    /// [`body_types`] of the path a routine's own `SET search_path` put in
    /// force, without the schemas the role may not use; read from the
    /// catalog again only after its type tables or that path changed.
    fn overridden_path_types(&self) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let mut ahead = cat.schemas_before_catalog();
        ahead.retain(|s| self.path_schema_usable(s));
        let temp = !cat.temp_types_after_catalog() && self.temp_relation_has_a_built_in_name();
        if ahead.is_empty() && !temp {
            return keyword_named_types(cat);
        }
        // the session's own temporary relations are no other session's
        if temp {
            return shadowed_types(cat, &ahead, true);
        }
        let database = cat.effective_database();
        let mut known = OVERRIDDEN.lock();
        let here = |(d, (_, read, _)): &(Option<String>, Known)| *d == database && *read == ahead;
        if let Some((_, (mark, _, names))) = known.iter().find(|k| here(k))
            && cat.type_tables_unchanged(mark)
        {
            return names.clone();
        }
        let names = shadowed_types(cat, &ahead, false);
        // a path read from older type tables is not asked for again
        known.retain(|k| !here(k));
        if known.len() == OVERRIDDEN_KEPT {
            known.remove(0);
        }
        known.push((database, (cat.type_tables_mark(), ahead, names.clone())));
        names
    }

    /// Read the path again once the role, its `$user`, changed.
    pub(crate) fn path_follows_role(&mut self) {
        if self.sess().path_role != self.current_role() {
            self.refresh_search_path();
        }
    }

    /// [`Self::parse_types`] for a statement of a running body: none
    /// under a maintenance operation's path, which shadows no built-in.
    pub(crate) fn body_types_now(&self) -> Vec<(String, String)> {
        if crate::maintenance_path::maintaining() {
            return Vec::new();
        }
        self.parse_types()
    }

    /// Whether one of the session's temporary relations is named as a
    /// built-in type is: a check of those few names, so a session whose
    /// temporary tables shadow nothing takes no mark of the type tables.
    fn temp_relation_has_a_built_in_name(&self) -> bool {
        let s = self.sess();
        s.temp_namespace_made
            && (s.temp_tables.iter().chain(&s.temp_views))
                .any(|n| crate::conversions::regtype_name_to_oid(n).is_some())
    }

    /// Whether the session's search path puts a user type ahead of the
    /// built-in of its name, so a bare type name reads otherwise than the
    /// default path reads it; a parse made under one path is then no
    /// answer for the same text under another.
    pub fn path_shadows_a_type(&self) -> bool {
        self.with_shadowed_types(|names| !names.is_empty())
    }
}
