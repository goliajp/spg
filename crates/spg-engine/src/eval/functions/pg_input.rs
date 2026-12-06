//! Soft input validation for PostgreSQL built-in types.

use alloc::string::{String, ToString};
use spg_sql::ast::CastTarget;
use spg_storage::Value;

use super::{EvalError, arg_type_list};

pub(super) fn is_valid(args: &[Value]) -> Result<Value<'static>, EvalError> {
    if args.len() != 2 {
        return Err(EvalError::WrongArity {
            name: String::from("pg_input_is_valid"),
            types: arg_type_list(args),
        });
    }
    let (input, ty) = match (&args[0], &args[1]) {
        (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
        (Value::Text(s), Value::Text(t)) => (s.to_string(), t.to_ascii_lowercase()),
        _ => {
            return Err(EvalError::TypeMismatch {
                detail: "pg_input_is_valid(): both args must be text".into(),
            });
        }
    };
    // Cover the common builtin types the ORM crowd probes.
    let ok = match ty.as_str() {
        "integer" | "int" | "int4" => input.trim().parse::<i32>().is_ok(),
        "smallint" | "int2" => input.trim().parse::<i16>().is_ok(),
        "bigint" | "int8" => input.trim().parse::<i64>().is_ok(),
        "real" | "float4" | "double precision" | "float8" => input.trim().parse::<f64>().is_ok(),
        "boolean" | "bool" => {
            matches!(
                input.trim().to_ascii_lowercase().as_str(),
                "t" | "true" | "yes" | "on" | "1" | "f" | "false" | "no" | "off" | "0"
            )
        }
        "text" | "varchar" | "character varying" | "char" | "bpchar" => true,
        "numeric" | "decimal" => {
            let t = input.trim();
            !t.is_empty()
                && t.chars().all(|c| {
                    c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E'
                })
        }
        name if !crate::replay_mode::older_release()
            && crate::conversions::type_name_to_data_type(name)
                .is_some_and(spg_storage::shapeable) =>
        {
            crate::eval::cast::cast_value_ref_in(Value::text(input), &CastTarget::Named(ty), false)
                .is_ok()
        }
        _ => true, // Unknown type — best-effort.
    };
    Ok(Value::Bool(ok))
}
