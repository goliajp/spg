//! `nextval`, `currval` and `setval` as the value dispatch sees them.

use super::*;
use crate::eval::NO_FUNCTION_HINT;
use crate::eval::functions::arg_type_list;

pub(super) fn apply(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    match name {
        "__setval_draw" => {
            let Some(Value::Text(key)) = args.first() else {
                return Ok(Value::Null);
            };
            // PostgreSQL's setval is strict: a NULL argument answers NULL.
            let value = match args.get(1) {
                Some(Value::SmallInt(v)) => i64::from(*v),
                Some(Value::Int(v)) => i64::from(*v),
                Some(Value::BigInt(v)) => *v,
                Some(Value::Null) | None => return Ok(Value::Null),
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "function setval(regclass, {}) does not exist{NO_FUNCTION_HINT}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let is_called = match args.get(2) {
                None => true,
                Some(Value::Bool(b)) => *b,
                Some(Value::Null) => return Ok(Value::Null),
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "function setval(regclass, bigint, {}) does not exist",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if ctx.typing_only {
                return Ok(Value::BigInt(value));
            }
            crate::stmt_sequences::set(key, value, is_called)
                .map(Value::BigInt)
                .map_err(storage_error)
        }
        "__lastval_draw" => {
            if ctx.typing_only {
                return Ok(Value::BigInt(0));
            }
            crate::stmt_sequences::last()
                .map(Value::BigInt)
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "lastval is not yet defined in this session".into(),
                })
        }
        // v7.17.0 Phase 1.1 — SEQUENCE accessor functions.
        // 9.2.0 — `nextval` / `currval` rewritten by the engine; see
        // `stmt_sequences`. The executor types a projection by evaluating
        // it once before it runs; that evaluation must not move a
        // sequence.
        "__nextval_draw" => {
            let Some(Value::Text(key)) = args.first() else {
                return Ok(Value::Null);
            };
            if ctx.typing_only {
                return Ok(Value::BigInt(0));
            }
            crate::stmt_sequences::draw(key)
                .map(Value::BigInt)
                .map_err(storage_error)
        }
        "__currval_draw" => {
            let Some(Value::Text(key)) = args.first() else {
                return Ok(Value::Null);
            };
            if ctx.typing_only {
                return Ok(Value::BigInt(0));
            }
            crate::stmt_sequences::current(key)
                .map(Value::BigInt)
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "currval of sequence \"{}\" is not yet defined in this session",
                        spg_sql::namespace::bare_of(key)
                    ),
                })
        }
        "nextval" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from("nextval"),
                    types: arg_type_list(args),
                });
            }
            let seq_name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "nextval() argument must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // a routine's body draws from the copy its statement holds
            if let Some(key) = crate::stmt_sequences::held_key(&seq_name) {
                let v = if ctx.typing_only {
                    Ok(0)
                } else {
                    crate::stmt_sequences::draw(&key)
                };
                return v.map(Value::BigInt).map_err(storage_error);
            }
            if let Some(e) = crate::stmt_sequences::refusal("nextval", &seq_name) {
                return Err(e);
            }
            let resolver = ctx
                .sequence_resolver
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "nextval() requires a sequence resolver (read-only context)".into(),
                })?;
            let v = resolver(SequenceOp::Next(seq_name))?;
            Ok(Value::BigInt(v))
        }
        "currval" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from("currval"),
                    types: arg_type_list(args),
                });
            }
            let seq_name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "currval() argument must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if let Some(key) = crate::stmt_sequences::held_key(&seq_name) {
                return crate::stmt_sequences::current(&key)
                    .map(Value::BigInt)
                    .ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "currval of sequence \"{}\" is not yet defined in this session",
                            spg_sql::namespace::bare_of(&key)
                        ),
                    });
            }
            if let Some(e) = crate::stmt_sequences::refusal("currval", &seq_name) {
                return Err(e);
            }
            let resolver = ctx
                .sequence_resolver
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "currval() requires a sequence resolver (read-only context)".into(),
                })?;
            let v = resolver(SequenceOp::Curr(seq_name))?;
            Ok(Value::BigInt(v))
        }
        // "setval": the dispatch routes nothing else here.
        _ => {
            if args.len() != 2 && args.len() != 3 {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from("setval"),
                    types: arg_type_list(args),
                });
            }
            let seq_name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "setval() name argument must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let value = match &args[1] {
                Value::SmallInt(n) => i64::from(*n),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "setval() value argument must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let is_called = if args.len() == 3 {
                match &args[2] {
                    Value::Bool(b) => *b,
                    Value::Null => return Ok(Value::Null),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: format!(
                                "setval() is_called argument must be BOOL, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            } else {
                true
            };
            if let Some(key) = crate::stmt_sequences::held_key(&seq_name) {
                let v = if ctx.typing_only {
                    Ok(value)
                } else {
                    crate::stmt_sequences::set(&key, value, is_called)
                };
                return v.map(Value::BigInt).map_err(storage_error);
            }
            if let Some(e) = crate::stmt_sequences::refusal("setval", &seq_name) {
                return Err(e);
            }
            let resolver = ctx
                .sequence_resolver
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "setval() requires a sequence resolver (read-only context)".into(),
                })?;
            let v = resolver(SequenceOp::Set {
                name: seq_name,
                value,
                is_called,
            })?;
            Ok(Value::BigInt(v))
        }
    }
}

/// A storage error as the wire would say it. The wire strips one class
/// prefix, so an `Unsupported` one hands over its sentence alone.
fn storage_error(e: spg_storage::StorageError) -> EvalError {
    let detail = match e {
        spg_storage::StorageError::Unsupported(m) => m,
        other => crate::sqlstate::error_to_wire(&crate::EngineError::Storage(other)).1,
    };
    EvalError::TypeMismatch { detail }
}
