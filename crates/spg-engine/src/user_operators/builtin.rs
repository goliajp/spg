//! Built-in routines that can back a stored user operator.

use alloc::string::String;

use spg_storage::{DataType, Value};

use crate::{Engine, EngineError, eval::EvalError};

// Built-in keys have no argument list, unlike every stored user routine key.
pub(super) const INT4PL_KEY: &str = "pg_catalog\0int4pl";
pub(super) const INT4PL_OID: i64 = 177;
pub(super) const INT4PL_RESULT: DataType = DataType::Int;
pub(super) const INT4PL_NAME: &str = "int4pl";

pub(super) fn resolve(
    engine: &Engine,
    name: &str,
    args: &[String],
) -> Result<Option<String>, EngineError> {
    if spg_sql::namespace::bare_of(name) != INT4PL_NAME {
        return Ok(None);
    }
    Ok(crate::system_catalog::builtin_function(name, Some(args))?
        .filter(|(oid, _)| *oid == INT4PL_OID && !engine.builtin_taken(*oid))
        .map(|_| String::from(INT4PL_KEY)))
}

pub(super) fn call(args: &[Value<'_>]) -> Result<Option<Value<'static>>, EvalError> {
    crate::eval::functions::operator_call::call(INT4PL_NAME, args)
}
