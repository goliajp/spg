//! What a scalar PL/pgSQL call answers.

use spg_storage::Value;

use crate::eval::EvalError;

/// A scalar plpgsql call's value: a void value, not NULL, for a VOID
/// function (PostgreSQL 18.6's; a SQL function's is NULL), an error for a
/// body that fell out of the bottom, else the declared return type's.
pub(crate) fn scalar_result(
    cat: &spg_storage::Catalog,
    def: &spg_storage::FunctionDef,
    out: Option<Value<'static>>,
) -> Result<Value<'static>, EvalError> {
    let declared = def.returns.trim();
    let Some(v) = out else {
        if declared.eq_ignore_ascii_case("VOID") {
            return Ok(Value::Void);
        }
        return Err(EvalError::InContext {
            inner: alloc::boxed::Box::new(EvalError::Raised {
                sqlstate: "2F005".into(),
                message: "control reached end of function without RETURN".into(),
            }),
            context: alloc::format!("PL/pgSQL function {}", crate::plpgsql::routine_label(def)),
        });
    };
    // a row of OUT parameters is already the result
    if declared.eq_ignore_ascii_case("record") {
        return Ok(v);
    }
    if let Some(row) = crate::plpgsql::as_composite(cat, declared, v.clone()) {
        return row;
    }
    crate::eval::cast::cast_value(
        v.into_owned(),
        spg_sql::ast::CastTarget::Named(alloc::string::String::from(declared)),
    )
    .map_err(|e| crate::plpgsql::errors::casting_return(def, e))
}
