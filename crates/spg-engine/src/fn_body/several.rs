//! A `LANGUAGE sql` body of several statements that only read runs each
//! in turn, as PostgreSQL 18.6 runs it: the queries before the last for
//! what they do (their rows go nowhere), the last one answering. One that
//! writes is run as PL/pgSQL instead (`writing_calls::sql_bodies`).

use alloc::vec::Vec;

use spg_sql::ast::{SelectStatement, Statement};
use spg_storage::{FunctionDef, Value};

use crate::Engine;
use crate::eval::EvalError;

/// The queries of `def`'s body before its last, and `def` with the last as
/// its whole body; `None` for a body of one statement or one that writes.
/// Its type names are read on `path`.
pub(crate) fn split(
    def: &FunctionDef,
    path: super::reading::Path<'_>,
) -> Option<(Vec<SelectStatement>, FunctionDef)> {
    if !def.language.eq_ignore_ascii_case("sql") {
        return None;
    }
    let types = super::reading::body_types(def, path);
    let mut stmts = spg_sql::parser::parse_stored_statements_reading(&def.body, &types).ok()?;
    if stmts.len() < 2 || !stmts.iter().all(|s| matches!(s, Statement::Select(_))) {
        return None;
    }
    let last = stmts.pop()?;
    let earlier = stmts
        .into_iter()
        .filter_map(|s| match s {
            Statement::Select(q) => Some(q),
            _ => None,
        })
        .collect();
    let mut only = def.clone();
    only.body = alloc::format!("{last}");
    Some((earlier, only))
}

/// `e`, raised by statement `n` of `def`'s body, with PostgreSQL's CONTEXT.
pub(crate) fn in_statement(e: EvalError, def: &FunctionDef, n: usize) -> EvalError {
    EvalError::InContext {
        inner: alloc::boxed::Box::new(e),
        context: alloc::format!("SQL function \"{}\" statement {n}", def.bare_name()),
    }
}

impl Engine {
    /// Run the queries before the last of `def`'s body with its arguments
    /// `args` (named `names`), their rows dropped.
    pub(crate) fn run_earlier_queries(
        &self,
        def: &FunctionDef,
        earlier: &[SelectStatement],
        names: &[alloc::string::String],
        args: &[Value<'static>],
    ) -> Result<(), EvalError> {
        let as_role = def.security_definer.then(|| def.owner.as_deref()).flatten();
        for (i, stmt) in earlier.iter().enumerate() {
            let bound = (self.refuse_duplicate_names_in_query(stmt))
                .map_err(crate::plpgsql::errors::engine_to_eval)
                .and_then(|()| {
                    crate::eval::bind_user_fn_args(self.active_catalog(), stmt, def, names, args)
                })
                .and_then(|q| {
                    self.exec_select_cancel_as(&q, crate::CancelToken::none(), as_role)
                        .map_err(crate::plpgsql::errors::engine_to_eval)
                });
            bound.map_err(|e| in_statement(e, def, i + 1))?;
        }
        Ok(())
    }
}
