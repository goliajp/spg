//! A PL/pgSQL variable's declared type: every value stored in the
//! variable is converted to it, as PostgreSQL's assignment does.

use alloc::collections::BTreeMap;
use alloc::string::String;

use spg_storage::Value;

use crate::eval::EvalError;

fn type_key(name: &str) -> String {
    alloc::format!("\0type {}", name.to_ascii_lowercase())
}

/// The local holding `name`'s declared type, for a block that declares
/// `name` again to save and put back.
pub(crate) fn key(name: &str) -> String {
    type_key(name)
}

/// Record that `name` is declared `ty`. A type SPG does not know as a
/// built-in leaves values as they are.
pub(crate) fn declare(locals: &mut BTreeMap<String, Value<'_>>, name: &str, ty: &str) {
    if crate::conversions::type_name_to_data_type(ty).is_some() {
        locals.insert(type_key(name), Value::text(String::from(ty)));
    } else {
        locals.remove(&type_key(name));
    }
}

/// `v` converted to the type `declared` names, when SPG knows it, and held
/// to its length as a column's value is.
pub(crate) fn coerce(declared: &str, v: Value<'static>) -> Result<Value<'static>, EvalError> {
    use spg_storage::DataType;
    let Some(dt) = crate::conversions::type_name_to_data_type(declared) else {
        return Ok(v);
    };
    // an array type holds any number of dimensions; SPG casts only 1-D ones
    let two_d = crate::eval::values::array_len(&v).is_none()
        && crate::eval::values::array_elements(&v).is_some();
    if matches!(v, Value::Null) || two_d && declared.trim_end().ends_with("[]") {
        return Ok(v);
    }
    // a cast to varchar(n) or char(n) would cut the text; assignment
    // refuses what does not fit instead
    let (target, fit) = match dt {
        DataType::Varchar(_) | DataType::Char(_) => ("text", true),
        _ => (declared, false),
    };
    let v = crate::eval::cast::cast_value(v, crate::eval::declared_return_cast_target(target))?;
    if !fit {
        return Ok(v);
    }
    crate::conversions::coerce_value(v, dt, "", 0).map_err(crate::plpgsql::errors::engine_to_eval)
}

/// `v` converted to the declared type of the variable `name`.
pub(crate) fn coerce_for(
    locals: &BTreeMap<String, Value<'static>>,
    name: &str,
    v: Value<'static>,
) -> Result<Value<'static>, EvalError> {
    match locals.get(&type_key(name)) {
        Some(Value::Text(ty)) => coerce(ty, v),
        _ => Ok(v),
    }
}

/// The type `name` was declared with, when SPG knows it as a built-in.
pub(crate) fn declared<'a>(locals: &'a BTreeMap<String, Value<'_>>, name: &str) -> Option<&'a str> {
    match locals.get(&type_key(name)) {
        Some(Value::Text(ty)) => Some(ty),
        _ => None,
    }
}
