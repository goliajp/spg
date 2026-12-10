//! A statement of a plpgsql function's body, made ready to run on the
//! read path.

use spg_storage::Value;

use super::EvalError;

/// `stmt` from a plpgsql body with `$n` read as the function's n-th argument.
pub(super) fn with_positional(
    eng: &crate::Engine,
    def: &spg_storage::FunctionDef,
    stmt: &spg_sql::ast::Statement,
    args: &[Value<'static>],
) -> Result<spg_sql::ast::Statement, crate::triggers::TriggerError> {
    (eng.refuse_duplicate_names_in_body(stmt))
        .map_err(|e| crate::plpgsql::errors::sql_error(&def.name, &e))?;
    let mut bound = stmt.clone();
    crate::substitute::substitute_placeholders(&mut bound, args).map_err(|e| {
        crate::triggers::TriggerError::EvalFailed {
            function: def.name.clone(),
            cause: EvalError::TypeMismatch {
                detail: alloc::format!("{e}"),
            },
        }
    })?;
    Ok(bound)
}
