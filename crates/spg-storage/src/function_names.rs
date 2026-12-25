//! Which user functions and types a name reaches, and the function registry itself.
//!
//! A function is keyed the way a relation is: its bare name in `public`,
//! `schema\0name` in any other schema, `db\0schema\0name` in a database
//! `CREATE DATABASE` made. A name the client wrote arrives the way the
//! parser keeps it — `schema\0name` when a schema was written (`public`
//! included), bare when none was.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, database_of, is_qualified, qualified_key, schema_of};

use crate::{Catalog, FunctionDef, OidClass, StorageError, function_signature_key};

impl Catalog {
    /// The schemas an unqualified function or type name is looked up in,
    /// in order: the search path.
    pub(crate) fn object_path(&self) -> Vec<String> {
        self.names().search_path.clone()
    }

    /// Whether `schema` is on the search path.
    #[must_use]
    pub fn schema_on_path(&self, schema: &str) -> bool {
        self.names().search_path.iter().any(|s| s == schema)
    }

    /// The functions a written name reaches: a qualified one only its own
    /// schema's; a bare one each schema's on the path, where an earlier
    /// schema's function hides a later one's of the same signature.
    #[must_use]
    pub fn functions_on_path(&self, written: &str) -> Vec<&FunctionDef> {
        if is_qualified(written) {
            return self.functions_named(&self.here(schema_of(written), bare_of(written)));
        }
        let mut found: Vec<&FunctionDef> = Vec::new();
        for schema in self.object_path() {
            for f in self.functions_named(&self.here(&schema, written)) {
                // the same function by identity, not by what a call accepts
                let hidden = found.iter().any(|seen| {
                    crate::signature::identity_types(&seen.args_repr)
                        == crate::signature::identity_types(&f.args_repr)
                });
                if !hidden {
                    found.push(f);
                }
            }
        }
        found
    }

    /// The function a trigger runs, by the stored name the trigger keeps:
    /// the one without arguments, never another overload of the name.
    #[must_use]
    pub fn trigger_function(&self, name: &str) -> Option<(&String, &FunctionDef)> {
        self.functions
            .get_key_value(&crate::trigger_function_key(name))
    }

    /// The functions made in the session's database, by key.
    pub fn functions_here(&self) -> impl Iterator<Item = (&String, &FunctionDef)> {
        (self.functions.iter()).filter(|(_, f)| self.in_current_database(&f.name))
    }

    /// The views made in the session's database, by key.
    pub fn views_here(&self) -> impl Iterator<Item = &String> {
        (self.views_all().keys()).filter(|k| self.in_current_database(k))
    }

    /// The composite types made in the session's database, by key.
    pub fn composite_types_here(&self) -> impl Iterator<Item = (&String, &crate::CompositeDef)> {
        (self.composite_types().iter()).filter(|(k, _)| self.in_current_database(k))
    }

    /// Whether a bare name reaches any user function on the path; a range
    /// probe per schema, for a check made on every call.
    #[must_use]
    pub fn path_has_function(&self, bare: &str) -> bool {
        !self.functions.is_empty()
            && self.names().search_path.iter().any(|schema| {
                let head = format!("{}(", self.here(schema, bare)).to_ascii_lowercase();
                self.functions
                    .range(head.clone()..)
                    .next()
                    .is_some_and(|(k, _)| k.starts_with(&head))
            })
    }

    /// The overload `written(types)` names on the path, or every overload
    /// `written` reaches when no argument list was given.
    #[must_use]
    pub fn routines_on_path(&self, written: &str, types: Option<&[String]>) -> Vec<&FunctionDef> {
        let all = self.functions_on_path(written);
        let Some(types) = types else {
            return all;
        };
        let repr = alloc::format!("({})", types.join(", "));
        all.into_iter()
            .filter(|f| {
                crate::function_signature_key(&f.name, &f.args_repr)
                    == crate::function_signature_key(&f.name, &repr)
            })
            .collect()
    }

    /// Whether a call qualified with `schema` that no user function there
    /// answers reaches a built-in: only an installed extension's schema —
    /// pg_dump writes `public.uuid_generate_v4()`. `public.lower('x')` is
    /// PostgreSQL's "does not exist", `public` holding no `lower`.
    #[must_use]
    pub fn schema_reaches_builtins(&self, schema: &str) -> bool {
        self.extensions()
            .values()
            .any(|s| s.eq_ignore_ascii_case(schema))
    }

    /// Rename the one function keyed `key`: `ALTER FUNCTION f(int) RENAME`
    /// names one overload. It keeps its schema and its argument types.
    /// `false` when no function has that key.
    pub fn rename_function(&mut self, key: &str, new_name: &str) -> bool {
        let Some(mut def) = self.functions.make_mut().remove(key) else {
            return false;
        };
        let renamed = Self::in_database(
            database_of(&def.name),
            &qualified_key(def.schema(), new_name),
        )
        .into_owned();
        def.name = renamed;
        let new_key = function_signature_key(&def.name, &def.args_repr);
        self.move_oid(OidClass::Function, key, &new_key);
        self.retarget_function_uses(key, &def.name, &new_key);
        self.functions.make_mut().insert(new_key, def);
        true
    }

    /// Move the function keyed `key` into `schema`, keeping its name, its
    /// argument types and its OID; the new key, or `None` when that key is
    /// taken or no function has `key`.
    pub fn move_function(&mut self, key: &str, schema: &str) -> Option<String> {
        let def = self.functions.get(key)?;
        let name = Self::in_database(
            database_of(&def.name),
            &qualified_key(schema, bare_of(&def.name)),
        )
        .into_owned();
        let new_key = function_signature_key(&name, &def.args_repr);
        if self.functions.contains_key(&new_key) {
            return None;
        }
        let mut def = self.functions.make_mut().remove(key)?;
        def.name = name;
        self.move_oid(OidClass::Function, key, &new_key);
        self.retarget_function_uses(key, &def.name, &new_key);
        self.functions.make_mut().insert(new_key.clone(), def);
        Some(new_key)
    }

    /// The function keyed `key`, now of database `db` (a renamed one),
    /// keeping its schema, name, argument types and OID.
    pub(crate) fn move_function_to_database(&mut self, key: &str, db: &str) {
        let Some(mut def) = self.functions.make_mut().remove(key) else {
            return;
        };
        let name = spg_sql::namespace::database_key(db, def.schema(), def.bare_name());
        def.name = name;
        let new_key = function_signature_key(&def.name, &def.args_repr);
        self.move_oid(OidClass::Function, key, &new_key);
        self.retarget_function_uses(key, &def.name, &new_key);
        self.functions.make_mut().insert(new_key, def);
    }

    /// What names a function that moved or was renamed follows it: a
    /// trigger (by name, its function taking no arguments), an event trigger
    /// and an aggregate's state and final functions (by signature key).
    fn retarget_function_uses(&mut self, old_key: &str, new_name: &str, new_key: &str) {
        let calls = |t: &crate::TriggerDef| {
            t.mysql.is_none() && crate::trigger_function_key(&t.function) == old_key
        };
        if self.triggers.iter().any(calls) {
            let triggers = self.triggers.make_mut().iter_mut();
            triggers
                .filter(|t| calls(t))
                .for_each(|t| t.function = String::from(new_name));
        }
        self.retarget_event_triggers(old_key, new_key);
        self.retarget_aggregate_functions(old_key, new_key);
    }

    /// Where `CREATE FUNCTION`, `CREATE TYPE` or `CREATE DOMAIN` puts a
    /// written name: its own schema, or the first schema on the path that
    /// exists. `Err` names the schema that
    /// does not exist, or is empty when the path holds none.
    pub fn function_create_key(&self, written: &str) -> Result<String, String> {
        if is_qualified(written) {
            let schema = schema_of(written);
            return if self.schema_exists(schema) {
                Ok(self.here(schema, bare_of(written)))
            } else {
                Err(String::from(schema))
            };
        }
        self.object_path()
            .iter()
            .find(|s| self.schema_exists(s))
            .map(|s| self.here(s, written))
            .ok_or_else(String::new)
    }

    /// The key `schema.name` takes in the session's database.
    pub(crate) fn here(&self, schema: &str, name: &str) -> String {
        self.in_this_database(&qualified_key(schema, name))
            .into_owned()
    }
}

impl FunctionDef {
    /// The schema the function belongs to.
    #[must_use]
    pub fn schema(&self) -> &str {
        schema_of(&self.name)
    }

    /// The function's name without its schema, as `pg_proc.proname` has it.
    #[must_use]
    pub fn bare_name(&self) -> &str {
        bare_of(&self.name)
    }

    /// The name as a call written with its schema carries it, so the text
    /// reaches this function whatever the search path says.
    #[must_use]
    pub fn written_name(&self) -> String {
        alloc::format!(
            "{}{}{}",
            self.schema(),
            spg_sql::namespace::SEP,
            self.bare_name()
        )
    }
}

// Which user type — enum, composite or domain — a name reaches, keyed the
// same way.
impl Catalog {
    fn holds_user_type(&self, key: &str) -> bool {
        self.enum_types().contains_key(key)
            || self.composite_types().contains_key(key)
            || self.domain_types().contains_key(key)
            || self.range_type_of(key).is_some()
    }

    /// Each of the bare type names `names` that a user type on the search
    /// path is called, with the first schema there holding one.
    #[must_use]
    pub fn user_types_named<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(String, String)> {
        if self.enum_types.is_empty()
            && self.domain_types.is_empty()
            && self.composite_types.is_empty()
            && self.range_types.is_empty()
        {
            return Vec::new();
        }
        let path = self.object_path();
        (names.into_iter())
            .filter_map(|name| {
                let schema = path
                    .iter()
                    .find(|s| self.holds_user_type(&self.here(s, name)))?;
                Some((String::from(name), schema.clone()))
            })
            .collect()
    }

    /// The stored key of the user type a written name reaches: a
    /// qualified name only its own schema's; a bare one the first on the
    /// search path that holds it (`public` alone for a session that never
    /// set a path). A stored reference is looked up by its key directly,
    /// never through here. DDL naming a type by name (`DROP TYPE "int"`)
    /// looks it up here, its quotes gone.
    #[must_use]
    pub fn user_type_key(&self, written: &str) -> Option<String> {
        if is_qualified(written) {
            // pg_catalog holds no user type; its key would be public's
            if schema_of(written).eq_ignore_ascii_case("pg_catalog") {
                return None;
            }
            let key = self.here(schema_of(written), bare_of(written));
            return self.holds_user_type(&key).then_some(key);
        }
        self.user_type_on_path(written)
    }

    /// [`Self::user_type_key`] for a type name the parser read as a cast
    /// or column type target. A bare name the grammar reads as a built-in
    /// type (`numeric`, `interval`) reaches none there: the parser
    /// qualifies the quoted spelling (`"numeric"`) wherever it reaches a
    /// user type, so a bare one was written without quotes and is the
    /// built-in.
    #[must_use]
    pub fn typename_key(&self, written: &str) -> Option<String> {
        if !is_qualified(written) && self.keyword_type_is_built_in(written) {
            return None;
        }
        self.user_type_key(written)
    }

    /// [`Self::typename_key`] for the name of a parsed cast target. A
    /// keyword name the cast reads unquoted into a target of its own
    /// (`int`) was written in quotes when it is a name here, so it is
    /// looked up on the path even where the parser had no path to read
    /// it by (a stored function or view body). One pg_catalog also has
    /// (`"interval"`) is the built-in unless a schema the path lists
    /// before pg_catalog holds a user type of that name.
    #[must_use]
    pub fn cast_target_key(&self, written: &str) -> Option<String> {
        if spg_sql::keywords::is_catalog_cast_name(written) {
            return (self.schemas_before_catalog().iter())
                .map(|s| self.here(s, written))
                .find(|key| self.holds_user_type(key));
        }
        if spg_sql::keywords::is_quoted_only_cast_name(written) {
            return self.user_type_key(written);
        }
        self.typename_key(written)
    }

    /// The key a user type stored under `key` has in the session's
    /// database, as an expression of that type carries it. A column being
    /// defined keeps the bare key (`en`) where a created database keys the
    /// type with its database.
    #[must_use]
    pub fn stored_type_key(&self, key: &str) -> Option<String> {
        self.holds_user_type(key).then(|| {
            let database = self.names().database.clone();
            Self::in_database(database.as_deref(), crate::stored_type_key(key)).into_owned()
        })
    }

    /// The stored key of the first user type called `bare` on the search
    /// path, as a namespace lookup finds it whatever the grammar reads the
    /// name as: `numeric` included.
    #[must_use]
    pub fn user_type_on_path(&self, bare: &str) -> Option<String> {
        self.object_path()
            .iter()
            .map(|s| self.here(s, bare))
            .find(|key| self.holds_user_type(key))
    }

    /// v7.12.4 — register a new user-defined function. With
    /// `or_replace = false`, errors if the name is taken. The
    /// engine validates the body before passing it here.
    pub fn create_function(
        &mut self,
        def: FunctionDef,
        or_replace: bool,
    ) -> Result<(), StorageError> {
        // v7.39 (read01 round 62) — functions are keyed by SIGNATURE, not by
        // name: `f(int)` and `f(text)` are two functions, as in PG. Keying by
        // name alone made a second overload an "already exists" error — so a
        // pg_dump carrying an overload set could not restore — and, worse, a
        // call to one overload silently ran the other.
        let key = function_signature_key(&def.name, &def.args_repr);
        if !or_replace && self.functions.contains_key(&key) {
            return Err(StorageError::Corrupt(format!(
                "function \"{}\" already exists with same argument types",
                spg_sql::namespace::display_key(&def.name)
            )));
        }
        // CREATE OR REPLACE keeps the function's OID, as on PostgreSQL.
        if self.oid_of(OidClass::Function, &key).is_none() {
            self.assign_oid(OidClass::Function, &key);
        }
        self.functions.make_mut().insert(key, def);
        Ok(())
    }

    /// v7.39 (read01 round 62) — drop ONE overload. `true` if it was there.
    pub fn drop_function_by_key(&mut self, key: &str) -> bool {
        let gone = self.functions.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::Function, key);
        }
        gone
    }

    /// v7.12.4 — remove a user-defined function by name. Returns
    /// `true` if a function was removed, `false` if none matched.
    /// Caller decides whether to surface `if_exists` semantics.
    /// v7.39 (read01 round 62) — with no signature, PG drops the function only
    /// when the name is unambiguous. SPG mirrors that: this removes EVERY
    /// overload of `name`, and the caller (ddl.rs) refuses the ambiguous case
    /// before getting here.
    pub fn drop_function(&mut self, name: &str) -> bool {
        let keys: Vec<String> = self
            .functions
            .iter()
            .filter(|(_, f)| f.name.eq_ignore_ascii_case(name))
            .map(|(k, _)| k.clone())
            .collect();
        let hit = !keys.is_empty();
        for k in keys {
            self.functions.make_mut().remove(&k);
            self.forget_oid(OidClass::Function, &k);
        }
        hit
    }
}
