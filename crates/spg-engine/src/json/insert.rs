use alloc::string::String;

use spg_storage::Value;

use super::{JsonValue, is_json_scalar, json_text_arg, parse, path_text_arg, resolve_array_index};
use crate::eval::EvalError;

/// `jsonb_insert(target, path, new_value [, insert_after])` —
/// insert at path. `insert_after` defaults to false.
///
///   * Array parent: insert before (or after) the index. Out-of-range
///     positive index → append; out-of-range negative → prepend.
///   * Object parent: key must NOT exist (PG raises). insert_after
///     has no effect for objects.
pub fn insert(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    insert_with_diagnostics(args, DuplicateKeyError::Legacy)
}

pub(crate) fn insert_jsonb(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    insert_with_diagnostics(args, DuplicateKeyError::Postgres)
}

fn insert_with_diagnostics(
    args: &[Value<'_>],
    duplicate_key_error: DuplicateKeyError,
) -> Result<Value<'static>, EvalError> {
    if !(3..=4).contains(&args.len()) {
        return Err(EvalError::WrongArity {
            name: alloc::string::String::from("jsonb_insert"),
            types: crate::eval::functions::arg_type_list(args),
        });
    }
    if args.iter().take(3).any(|v| matches!(v, Value::Null)) {
        return Ok(Value::Null);
    }
    let insert_after = match args.get(3) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(other) => {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "jsonb_insert() insert_after must be BOOL, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    };
    let doc_text = json_text_arg(&args[0], "jsonb_insert", "target")?;
    let path = path_text_arg(&args[1], "jsonb_insert")?;
    let new_text = json_text_arg(&args[2], "jsonb_insert", "new_value")?;
    let mut root = parse(doc_text).map_err(|e| EvalError::TypeMismatch {
        detail: alloc::format!("jsonb_insert(): invalid JSON target — {e}"),
    })?;
    // v7.39 (round 234) — PG returns the document untouched for an empty
    // path (SPG raised its own error) and refuses a scalar target with the
    // same wording jsonb_set uses.
    if path.is_empty() {
        return Ok(Value::json(root.to_json_text()));
    }
    if is_json_scalar(&root) {
        return Err(EvalError::TypeMismatch {
            detail: "cannot set path in scalar".into(),
        });
    }
    let new_val = parse(new_text).map_err(|e| EvalError::TypeMismatch {
        detail: alloc::format!("jsonb_insert(): invalid JSON new_value — {e}"),
    })?;
    insert_at_path(&mut root, &path, new_val, insert_after, duplicate_key_error)?;
    Ok(Value::json(root.to_json_text()))
}

fn insert_at_path(
    node: &mut JsonValue,
    path: &[String],
    new_val: JsonValue,
    insert_after: bool,
    duplicate_key_error: DuplicateKeyError,
) -> Result<(), EvalError> {
    let step = &path[0];
    let rest = &path[1..];
    if rest.is_empty() {
        return insert_at_leaf(node, step, new_val, insert_after, duplicate_key_error);
    }
    let child = match node {
        JsonValue::Object(entries) => {
            let Some(pos) = entries.iter().position(|(k, _)| k == step) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("jsonb_insert(): path {step:?} does not exist"),
                });
            };
            &mut entries[pos].1
        }
        JsonValue::Array(items) => {
            let Some(idx) = resolve_array_index(step, items.len()) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("jsonb_insert(): array index {step:?} out of range"),
                });
            };
            &mut items[idx]
        }
        _ => {
            return Err(EvalError::TypeMismatch {
                detail: "jsonb_insert(): parent at path is a scalar".into(),
            });
        }
    };
    insert_at_path(child, rest, new_val, insert_after, duplicate_key_error)
}

fn insert_at_leaf(
    node: &mut JsonValue,
    step: &str,
    new_val: JsonValue,
    insert_after: bool,
    duplicate_key_error: DuplicateKeyError,
) -> Result<(), EvalError> {
    match node {
        JsonValue::Object(entries) => {
            if entries.iter().any(|(k, _)| k == step) {
                return Err(duplicate_key_error.for_key(step));
            }
            entries.push((String::from(step), new_val));
            Ok(())
        }
        JsonValue::Array(items) => {
            let Ok(n) = step.parse::<i64>() else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "jsonb_insert(): array step must be integer, got {step:?}"
                    ),
                });
            };
            let mut idx = if n >= 0 {
                let i = n as usize;
                if i > items.len() { items.len() } else { i }
            } else {
                let from_end = items.len() as i64 + n;
                if from_end < 0 { 0 } else { from_end as usize }
            };
            if insert_after && idx < items.len() {
                idx += 1;
            }
            items.insert(idx, new_val);
            Ok(())
        }
        _ => Err(EvalError::TypeMismatch {
            detail: "jsonb_insert(): parent at path is a scalar".into(),
        }),
    }
}

#[derive(Clone, Copy)]
enum DuplicateKeyError {
    Legacy,
    Postgres,
}

impl DuplicateKeyError {
    fn for_key(self, key: &str) -> EvalError {
        if matches!(self, Self::Legacy) || crate::replay_mode::legacy_diagnostics() {
            return EvalError::TypeMismatch {
                detail: alloc::format!("jsonb_insert(): cannot replace existing key {key:?}"),
            };
        }
        EvalError::Raised {
            sqlstate: "22023".into(),
            message: "cannot replace existing key\nHINT:  Try using the function jsonb_set to replace key value."
                .into(),
        }
    }
}
