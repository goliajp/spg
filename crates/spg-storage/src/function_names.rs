//! Which user functions and types a name reaches, and the function
//! registry itself.
//!
//! A function is keyed the way a relation is: its bare name in `public`,
//! `schema\0name` in any other schema. A name the client wrote arrives the
//! way the parser keeps it — `schema\0name` when a schema was written
//! (`public` included), bare when none was.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of};

use crate::{Catalog, FunctionDef, OidClass, StorageError, function_signature_key};

impl Catalog {
    /// The schemas an unqualified function or type name is looked up in,
    /// in order: the search path, or `public` alone for a session that
    /// never set one.
    pub(crate) fn object_path(&self) -> Vec<String> {
        let path = &self.names().search_path;
        if path.is_empty() {
            alloc::vec![String::from("public")]
        } else {
            path.clone()
        }
    }

    /// The functions a written name reaches: a qualified one only its own
    /// schema's; a bare one each schema's on the path, where an earlier
    /// schema's function hides a later one's of the same signature.
    #[must_use]
    pub fn functions_on_path(&self, written: &str) -> Vec<&FunctionDef> {
        if is_qualified(written) {
            return self.functions_named(&qualified_key(schema_of(written), bare_of(written)));
        }
        let mut found: Vec<&FunctionDef> = Vec::new();
        for schema in self.object_path() {
            for f in self.functions_named(&qualified_key(&schema, written)) {
                let hidden = found.iter().any(|seen| {
                    crate::function_arg_types(&seen.args_repr)
                        == crate::function_arg_types(&f.args_repr)
                });
                if !hidden {
                    found.push(f);
                }
            }
        }
        found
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

    /// 9.0.0 (S1) — rename every overload of a function, keeping each
    /// one's signature key in step with its new name. Returns how many
    /// moved; 0 means the name was not there.
    ///
    /// `ALTER FUNCTION f() RENAME TO g` was refused outright ("not
    /// supported"), on the reasoning that the statement names one
    /// SIGNATURE and SPG carried only a bare name. The registry has been
    /// keyed by signature since round 62, so the reasoning went stale;
    /// the caller refuses the ambiguous case the way `DROP FUNCTION`
    /// does, and this moves what is left.
    pub fn rename_function(&mut self, name: &str, new_name: &str) -> usize {
        let keys: Vec<String> = self
            .functions
            .iter()
            .filter(|(_, f)| f.name.eq_ignore_ascii_case(name))
            .map(|(k, _)| k.clone())
            .collect();
        let mut moved = 0;
        for k in keys {
            let Some(mut def) = self.functions.make_mut().remove(&k) else {
                continue;
            };
            // The key is `<name>(<argtypes>)`; only the name part moves,
            // and the function stays in its schema.
            let renamed = qualified_key(def.schema(), new_name);
            let new_key = match k.split_once('(') {
                Some((_, args)) => alloc::format!("{renamed}({args}"),
                None => renamed.clone(),
            };
            def.name = renamed;
            self.move_oid(OidClass::Function, &k, &new_key);
            self.functions.make_mut().insert(new_key, def);
            moved += 1;
        }
        moved
    }

    /// Where `CREATE FUNCTION`, `CREATE TYPE` or `CREATE DOMAIN` puts a
    /// written name: its own schema, or the first schema on the path that
    /// exists. `Err` names the schema that
    /// does not exist, or is empty when the path holds none.
    pub fn function_create_key(&self, written: &str) -> Result<String, String> {
        if is_qualified(written) {
            let schema = schema_of(written);
            return if self.schema_exists(schema) {
                Ok(qualified_key(schema, bare_of(written)))
            } else {
                Err(String::from(schema))
            };
        }
        self.object_path()
            .iter()
            .find(|s| self.schema_exists(s))
            .map(|s| qualified_key(s, written))
            .ok_or_else(String::new)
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
    }

    /// The stored key of the user type a written name reaches: a
    /// qualified name only its own schema's; a bare one the first on the
    /// search path that holds it (`public` alone for a session that never
    /// set a path). A stored reference is looked up by its key directly,
    /// never through here.
    #[must_use]
    pub fn user_type_key(&self, written: &str) -> Option<String> {
        if is_qualified(written) {
            let key = qualified_key(schema_of(written), bare_of(written));
            return self.holds_user_type(&key).then_some(key);
        }
        self.object_path()
            .iter()
            .map(|s| qualified_key(s, written))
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
                "function \"{}\" already exists (drop or use CREATE OR REPLACE)",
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
