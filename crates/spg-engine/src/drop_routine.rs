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
fn shown_type(raw: &str) -> String {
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
                            "{name}({}) is not a procedure",
                            sig.join(", ")
                        )));
                    }
                    doomed.push(key);
                }
                None if if_exists => {
                    let sig: Vec<String> = args
                        .iter()
                        .flatten()
                        .map(|t| pg_signature_type_name(t))
                        .collect();
                    self.notice(alloc::format!(
                        "{} {name}({}) does not exist, skipping",
                        noun(kind),
                        sig.join(",")
                    ));
                }
                None => {
                    return Err(EngineError::Unsupported(match args {
                        Some(types) => {
                            let sig: Vec<String> = types.iter().map(|t| shown_type(t)).collect();
                            alloc::format!(
                                "{} {name}({}) does not exist",
                                match kind {
                                    RoutineKind::Procedure => "procedure",
                                    _ => "function",
                                },
                                sig.join(", ")
                            )
                        }
                        None => alloc::format!(
                            "could not find a {} named \"{name}\"",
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

    /// The catalog key of the one routine `name(args)` names, or `None`.
    fn routine_key(
        &self,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<String>, EngineError> {
        let cat = self.active_catalog();
        if let Some(types) = args {
            let key = spg_storage::function_signature_key(
                name,
                &alloc::format!("({})", types.join(", ")),
            );
            return Ok(cat.functions().contains_key(&key).then_some(key));
        }
        let keys: Vec<&String> = cat
            .functions()
            .iter()
            .filter(|(_, f)| f.name.eq_ignore_ascii_case(name))
            .map(|(k, _)| k)
            .collect();
        match keys.as_slice() {
            [] => Ok(None),
            [k] => Ok(Some((*k).clone())),
            // PG refuses a bare name when it is overloaded: it cannot know
            // which one is meant.
            _ => Err(EngineError::Unsupported(alloc::format!(
                "function name \"{name}\" is not unique DETAIL: Specify the argument list to select the function unambiguously."
            ))),
        }
    }
}
