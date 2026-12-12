use super::JsonValue;
use crate::eval::EvalError;

pub(super) fn non_object(name: &str, value: &JsonValue, mysql: bool) -> EvalError {
    if matches!(name, "json_each" | "json_each_text") && current_diagnostic(mysql) {
        let message = if matches!(value, JsonValue::Array(_)) {
            "cannot deconstruct an array as an object"
        } else {
            "cannot deconstruct a scalar"
        };
        return EvalError::Raised {
            sqlstate: "22023".into(),
            message: message.into(),
        };
    }
    EvalError::TypeMismatch {
        detail: alloc::format!("cannot call {name} on a non-object ({value:?})"),
    }
}

pub(super) fn non_array(name: &str, value: &JsonValue, mysql: bool) -> EvalError {
    if matches!(name, "json_array_elements" | "json_array_elements_text")
        && current_diagnostic(mysql)
    {
        let shape = if matches!(value, JsonValue::Object(_)) {
            "non-array"
        } else {
            "scalar"
        };
        return EvalError::Raised {
            sqlstate: "22023".into(),
            message: alloc::format!("cannot call {name} on a {shape}"),
        };
    }
    EvalError::TypeMismatch {
        detail: alloc::format!("cannot extract elements from a non-array ({name}: got {value:?})"),
    }
}

fn current_diagnostic(mysql: bool) -> bool {
    !mysql && !crate::replay_mode::older_release() && !crate::replay_mode::stored()
}
