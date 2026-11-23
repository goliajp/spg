//! `DROP {FUNCTION | PROCEDURE | ROUTINE}`, answered as PostgreSQL 18.6 answers it.
//!
//! It took one name, so a list was a syntax error; PROCEDURE and ROUTINE
//! were accepted and did nothing, so `DROP ROUTINE f(int)` left `f` in
//! place. A missing function said `function "f" does not exist` whatever the statement named.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::RoutineKind;

use crate::ddl::pg_signature_type_name;
use crate::{Engine, EngineError, QueryResult};

fn noun(kind: RoutineKind) -> &'static str {
    match kind {
        RoutineKind::Function => "function",
        RoutineKind::Procedure => "procedure",
        RoutineKind::Routine => "routine",
    }
}

/// A type as an error message names it (`int` → `integer`).
pub(crate) fn shown_type(raw: &str) -> String {
    crate::conversions::type_name_to_data_type(raw)
        .and_then(crate::eval::pg_typeof_name_for_datatype)
        .map_or_else(|| String::from(raw.trim()), String::from)
}

/// PostgreSQL's words for a function a statement names that is not there:
/// with a signature, the signature in canonical type names; without one, the name.
pub(crate) fn function_missing(name: &str, args: Option<&[String]>) -> EngineError {
    let shown = spg_sql::namespace::display_key(name);
    EngineError::Unsupported(match args {
        Some(types) => {
            let sig: Vec<String> = types.iter().map(|t| shown_type(t)).collect();
            alloc::format!("function {shown}({}) does not exist", sig.join(", "))
        }
        None => alloc::format!("could not find a function named \"{shown}\""),
    })
}

impl Engine {
    pub(crate) fn exec_drop_function(
        &mut self,
        kind: RoutineKind,
        items: &[(String, Option<Vec<String>>)],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        // Every name is found before any is dropped: PostgreSQL drops all of a list or none.
        let mut doomed: Vec<String> = Vec::new();
        // a built-in is refused only once every name is found
        let mut pinned: Option<String> = None;
        for (name, args) in items {
            let shown = spg_sql::namespace::display_key(name);
            self.refuse_aggregate_as_function(name, args.as_deref())?;
            let key = match self.routine_key(name, args.as_deref()) {
                // a schema or a type the signature names is missing
                Err(EngineError::Unsupported(msg))
                    if if_exists && msg.ends_with("does not exist") =>
                {
                    self.notice(alloc::format!("{msg}, skipping"));
                    continue;
                }
                other => other?,
            };
            // FUNCTION and PROCEDURE each name only their own kind: a bare
            // name of the other is not found, a signature of it refused
            let other_kind = key.as_deref().and_then(|k| {
                let procedure =
                    crate::procedure::is_procedure(self.active_catalog().function_by_key(k)?);
                match kind {
                    RoutineKind::Function if procedure => Some("function"),
                    RoutineKind::Procedure if !procedure => Some("procedure"),
                    _ => None,
                }
            });
            let key = match (other_kind, args) {
                (Some(not), Some(sig)) => {
                    let sig: Vec<String> = sig.iter().map(|t| shown_type(t)).collect();
                    return Err(EngineError::Unsupported(alloc::format!(
                        "{shown}({}) is not a {not}",
                        sig.join(", ")
                    )));
                }
                (Some(_), None) => None,
                (None, _) => key,
            };
            if key.is_none()
                && (args.is_some() || kind != RoutineKind::Procedure)
                && let Some((_, sig)) =
                    crate::system_catalog::builtin_function(name, args.as_deref())?
            {
                if kind == RoutineKind::Procedure {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "{sig} is not a procedure"
                    )));
                }
                self.require_owner(None, || alloc::format!("function {shown}"))?;
                pinned.get_or_insert(sig);
                continue;
            }
            match key {
                Some(key) => {
                    self.require_function_owner(&key, || alloc::format!("function {shown}"))?;
                    doomed.push(key);
                }
                None if if_exists => {
                    let sig: Vec<String> = args
                        .iter()
                        .flatten()
                        .map(|t| pg_signature_type_name(t))
                        .collect();
                    self.notice(alloc::format!(
                        "{} {shown}({}) does not exist, skipping",
                        noun(kind),
                        sig.join(",")
                    ));
                }
                None => {
                    return Err(EngineError::Unsupported(match args {
                        Some(types) => {
                            let sig: Vec<String> = types.iter().map(|t| shown_type(t)).collect();
                            alloc::format!(
                                "{} {shown}({}) does not exist",
                                match kind {
                                    RoutineKind::Procedure => "procedure",
                                    _ => "function",
                                },
                                sig.join(", ")
                            )
                        }
                        None => alloc::format!(
                            "could not find a {} named \"{shown}\"",
                            match kind {
                                RoutineKind::Procedure => "procedure",
                                _ => "function",
                            }
                        ),
                    }));
                }
            }
        }
        if let Some(sig) = pinned {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop function {sig} because it is required by the database system"
            )));
        }
        for key in &doomed {
            self.drop_function_dependents(key, cascade)?;
            self.drop_aggregates_using(key, cascade)?;
        }
        let n = doomed.len();
        for key in doomed {
            self.active_catalog_mut().drop_function_by_key(&key);
        }
        Ok(QueryResult::CommandOk {
            affected: n,
            modified_catalog: n > 0,
        })
    }

    /// A signature's types the way a function's key holds them: a type
    /// made here by the key it reaches (on the search path when written
    /// bare), a built-in one as written, array dimensions kept. A schema
    /// that does not exist is refused.
    pub(crate) fn signature_types(&self, types: &[String]) -> Result<Vec<String>, EngineError> {
        types.iter().map(|t| self.signature_type(t)).collect()
    }

    pub(crate) fn signature_type(&self, written: &str) -> Result<String, EngineError> {
        let t = written.trim();
        let base = t.trim_end_matches("[]").trim_end();
        let dims = &t[base.len()..];
        let cat = self.active_catalog();
        let key = match base.split_once('.') {
            Some((schema, name)) => {
                if schema.eq_ignore_ascii_case("pg_catalog") {
                    return Ok(alloc::format!("{name}{dims}"));
                }
                if !spg_storage::is_builtin_schema(schema) && !cat.schema_exists(schema) {
                    return Err(crate::schema_acl::schema_missing(schema));
                }
                cat.user_type_key(&spg_sql::namespace::written_key(
                    &spg_sql::namespace::qualified_key(schema, name),
                ))
            }
            None => cat.user_type_key(base),
        };
        // a schema-qualified table or view stands for its row type, held by its key
        let key = key.or_else(|| crate::plpgsql::row_types::qualified_relation_key(cat, base));
        if key.is_none() && crate::plpgsql::row_types::hides_public(cat, base) {
            return Ok(alloc::format!("pg_temp.{base}{dims}"));
        }
        Ok(match key {
            Some(k) => alloc::format!("{}{dims}", spg_sql::namespace::display_key(&k)),
            None => String::from(t),
        })
    }

    /// The first type in a signature that names no type at all, as written (`notype[]`).
    fn unknown_arg_type(&self, args: Option<&[String]>) -> Option<String> {
        let cat = self.active_catalog();
        args?
            .iter()
            .find(|t| {
                let base = t.trim().trim_end_matches("[]").trim_end();
                let made = cat.user_type_key(base).is_some()
                    || base.split_once('.').is_some_and(|(s, n)| {
                        cat.user_type_key(&spg_sql::namespace::written_key(
                            &spg_sql::namespace::qualified_key(s, n),
                        ))
                        .is_some()
                    });
                !made && (base.contains('.') || self.unknown_type_name(base).is_some())
            })
            .cloned()
    }

    /// The catalog key of the one routine `name(args)` names, or `None`.
    pub(crate) fn routine_key(
        &self,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<String>, EngineError> {
        if let Some((schema, _)) = name.split_once(spg_sql::namespace::SEP)
            && !spg_storage::is_builtin_schema(schema)
            && !self.active_catalog().schema_exists(schema)
        {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let written = args;
        let args = args.map(|a| self.signature_types(a)).transpose()?;
        let keys: Vec<String> = self
            .active_catalog()
            .routines_on_path(name, args.as_deref())
            .iter()
            .map(|f| spg_storage::function_signature_key(&f.name, &f.args_repr))
            .collect();
        match keys.as_slice() {
            // PostgreSQL resolves the signature's types first
            [] => match self.unknown_arg_type(written) {
                Some(t) => Err(EngineError::Unsupported(alloc::format!(
                    "type \"{t}\" does not exist"
                ))),
                None => Ok(None),
            },
            [k] if self.builtin_comes_first(name, written, k)? => Ok(None),
            [k] => Ok(Some((*k).clone())),
            // PG refuses a bare name when it is overloaded: it cannot know
            // which one is meant.
            _ => Err(EngineError::Unsupported(alloc::format!(
                "function name \"{}\" is not unique\nHINT:  Specify the argument list to select the function unambiguously.",
                spg_sql::namespace::display_key(name)
            ))),
        }
    }

    /// Whether a signature names the built-in function of that signature
    /// rather than the user's `key`: written without a schema, the search
    /// path reaches pg_catalog first unless it lists it after `key`'s
    /// schema; a schema written other than pg_catalog names no built-in.
    fn builtin_comes_first(
        &self,
        name: &str,
        written: Option<&[String]>,
        key: &str,
    ) -> Result<bool, EngineError> {
        let Some(def) = self.active_catalog().function_by_key(key) else {
            return Ok(false);
        };
        if written.is_none() {
            return Ok(false);
        }
        let schema = spg_sql::namespace::schema_of(&def.name);
        let raw = self.session_param("search_path");
        let ahead = crate::eval::functions::user_first::ahead_of_catalog(raw);
        if ahead.iter().any(|s| s.eq_ignore_ascii_case(schema)) {
            return Ok(false);
        }
        // a built-in taken over is no longer there to come first
        let found = crate::system_catalog::builtin_function(name, written)?;
        Ok(found.is_some_and(|(oid, _)| !self.builtin_taken(oid)))
    }

    /// The key `CREATE FUNCTION` stores a written name under: the schema
    /// written, or the first on the search path that exists.
    pub(crate) fn object_create_key(&self, written: &str) -> Result<String, EngineError> {
        self.active_catalog()
            .function_create_key(written)
            .map_err(|schema| {
                EngineError::Unsupported(if schema.is_empty() {
                    String::from("no schema has been selected to create in")
                } else {
                    alloc::format!("schema \"{schema}\" does not exist")
                })
            })
    }
}
