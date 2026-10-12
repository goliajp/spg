//! A PL/pgSQL variable's declared type: every value stored in the
//! variable is converted to it, as PostgreSQL's assignment does.

use alloc::collections::BTreeMap;
use alloc::string::String;

use spg_storage::Value;

use crate::eval::EvalError;

fn type_key(name: &str) -> String {
    alloc::format!("\0type {}", name.to_ascii_lowercase())
}

fn not_null_key(name: &str) -> String {
    alloc::format!("\0not null {}", name.to_ascii_lowercase())
}

/// The locals holding `name`'s declared type and NOT NULL, for a block
/// that declares `name` again to save and put back.
pub(crate) fn keys(name: &str) -> [String; 2] {
    [type_key(name), not_null_key(name)]
}

/// Record that `name` is declared `ty`, NOT NULL or not. A type SPG does
/// not know as a built-in leaves values as they are.
pub(crate) fn declare(
    locals: &mut BTreeMap<String, Value<'_>>,
    name: &str,
    ty: &str,
    not_null: bool,
) {
    if crate::conversions::type_name_to_data_type(ty).is_some() {
        locals.insert(type_key(name), Value::text(String::from(ty)));
    } else {
        locals.remove(&type_key(name));
    }
    if not_null {
        locals.insert(not_null_key(name), Value::Bool(true));
    } else {
        locals.remove(&not_null_key(name));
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

/// PG's refusal of NULL for a variable declared NOT NULL.
pub(crate) fn null_refused(name: &str) -> EvalError {
    let message =
        alloc::format!("null value cannot be assigned to variable \"{name}\" declared NOT NULL");
    let sqlstate = alloc::borrow::Cow::Borrowed("22004");
    EvalError::Raised { sqlstate, message }
}

/// `v` converted to the declared type of the variable `name`; NULL is
/// refused for one declared NOT NULL.
pub(crate) fn coerce_for(
    locals: &BTreeMap<String, Value<'static>>,
    name: &str,
    v: Value<'static>,
) -> Result<Value<'static>, EvalError> {
    if matches!(v, Value::Null) && locals.contains_key(&not_null_key(name)) {
        return Err(null_refused(name));
    }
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
