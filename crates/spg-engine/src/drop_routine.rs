//! `DROP {FUNCTION | PROCEDURE | ROUTINE}`, answered as PostgreSQL 18.6
//! answers it.
//!
//! It took one name, so a list was a syntax error; PROCEDURE and ROUTINE
//! were accepted and did nothing, so `DROP ROUTINE f(int)` left `f` in
//! place. A missing function said `function "f" does not exist` whatever
//! the statement named.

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

impl Engine {
    pub(crate) fn exec_drop_function(
        &mut self,
        kind: RoutineKind,
        items: &[(String, Option<Vec<String>>)],
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        // Every name is found before any is dropped: PostgreSQL drops all
        // of a list or none.
        let mut doomed: Vec<String> = Vec::new();
        for (name, args) in items {
            let shown = spg_sql::namespace::display_key(name);
            // A bare PROCEDURE name looks for procedures only, and SPG has
            // none; with a signature PostgreSQL says what it found instead.
            let key = if kind == RoutineKind::Procedure && args.is_none() {
                None
            } else {
                self.routine_key(name, args.as_deref())?
            };
            match key {
                Some(key) => {
                    // SPG makes functions only, so no routine is a procedure.
                    if kind == RoutineKind::Procedure {
                        let sig = args.as_deref().unwrap_or_default();
                        let sig: Vec<String> = sig.iter().map(|t| shown_type(t)).collect();
                        return Err(EngineError::Unsupported(alloc::format!(
                            "{shown}({}) is not a procedure",
                            sig.join(", ")
                        )));
                    }
                    doomed.push(key);
                }
                // PostgreSQL resolves the signature's types first
                None if self.unknown_arg_type(args.as_deref()).is_some() => {
                    let t = self.unknown_arg_type(args.as_deref()).unwrap_or_default();
                    let msg = alloc::format!("type \"{t}\" does not exist");
                    if !if_exists {
                        return Err(EngineError::Unsupported(msg));
                    }
                    self.notice(alloc::format!("{msg}, skipping"));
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
        let n = doomed.len();
        for key in doomed {
            self.active_catalog_mut().drop_function_by_key(&key);
        }
        Ok(QueryResult::CommandOk {
            affected: n,
            modified_catalog: n > 0,
        })
    }

    /// The first type in a signature that names no type at all.
    fn unknown_arg_type(&self, args: Option<&[String]>) -> Option<String> {
        let cat = self.active_catalog();
        args?
            .iter()
            .find(|t| {
                let base = t.trim().to_ascii_lowercase();
                crate::conversions::type_name_to_data_type(&base).is_none()
                    && crate::conversions::regtype_name_to_oid(&base).is_none()
                    && cat.user_type_key(t.trim()).is_none()
            })
            .cloned()
    }

    /// The catalog key of the one routine `name(args)` names, or `None`.
    pub(crate) fn routine_key(
        &self,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<String>, EngineError> {
        let keys: Vec<String> = self
            .active_catalog()
            .routines_on_path(name, args)
            .iter()
            .map(|f| spg_storage::function_signature_key(&f.name, &f.args_repr))
            .collect();
        match keys.as_slice() {
            [] => Ok(None),
            [k] => Ok(Some((*k).clone())),
            // PG refuses a bare name when it is overloaded: it cannot know
            // which one is meant.
            _ => Err(EngineError::Unsupported(alloc::format!(
                "function name \"{}\" is not unique DETAIL: Specify the argument list to select the function unambiguously.",
                spg_sql::namespace::display_key(name)
            ))),
        }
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
