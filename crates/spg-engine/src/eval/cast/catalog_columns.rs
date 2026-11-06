//! A column of a catalog type (`tid`, `cid`, `oidvector`, `int2vector`)
//! takes a string the way the type's input function does.

use spg_storage::{DataType, Value};

use crate::eval::EvalError;

/// `text` as a value of `ty`, one of the four.
pub(crate) fn from_text(text: &str, ty: DataType) -> Result<Value<'static>, EvalError> {
    let name = match ty {
        DataType::Tid => {
            return super::parse_tid_text(text).ok_or_else(|| EvalError::TypeMismatch {
                detail: alloc::format!("invalid input syntax for type tid: \"{text}\""),
            });
        }
        DataType::Cid => "cid",
        DataType::OidVector => "oidvector",
        _ => "int2vector",
    };
    let v = super::cast_catalog_scalar(name, &Value::text(alloc::string::String::from(text)));
    v.map(|v| v.unwrap_or(Value::Null))
}
