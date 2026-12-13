//! Built-in routines that can back a stored user operator.

use alloc::string::String;

use spg_storage::{DataType, Value};

use crate::{Engine, EngineError, eval::EvalError};

// built-in keys have no argument list, unlike stored user routine keys
pub(super) struct Builtin {
    key: &'static str,
    pub(super) oid: i64,
    pub(super) result: DataType,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        key: "pg_catalog\0int4pl",
        oid: 177,
        result: DataType::Int,
    },
    Builtin {
        key: "pg_catalog\0int4mi",
        oid: 181,
        result: DataType::Int,
    },
    Builtin {
        key: "pg_catalog\0int4mul",
        oid: 141,
        result: DataType::Int,
    },
    Builtin {
        key: "pg_catalog\0int4div",
        oid: 154,
        result: DataType::Int,
    },
    Builtin {
        key: "pg_catalog\0int4eq",
        oid: 65,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int4lt",
        oid: 66,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int4ne",
        oid: 144,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int4gt",
        oid: 147,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int4le",
        oid: 149,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int4ge",
        oid: 150,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int8pl",
        oid: 463,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int8mi",
        oid: 464,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int8mul",
        oid: 465,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int8div",
        oid: 466,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int8eq",
        oid: 467,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int8ne",
        oid: 468,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int8lt",
        oid: 469,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int8gt",
        oid: 470,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int8le",
        oid: 471,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int8ge",
        oid: 472,
        result: DataType::Bool,
    },
];

const MIXED_INTEGER_BUILTINS: &[Builtin] = &[
    Builtin {
        key: "pg_catalog\0int48pl",
        oid: 1278,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int84pl",
        oid: 1274,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int48mi",
        oid: 1279,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int84mi",
        oid: 1275,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int48mul",
        oid: 1280,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int84mul",
        oid: 1276,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int48div",
        oid: 1281,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int84div",
        oid: 1277,
        result: DataType::BigInt,
    },
    Builtin {
        key: "pg_catalog\0int48eq",
        oid: 852,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int84eq",
        oid: 474,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int48ne",
        oid: 853,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int84ne",
        oid: 475,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int48lt",
        oid: 854,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int84lt",
        oid: 476,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int48gt",
        oid: 855,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int84gt",
        oid: 477,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int48le",
        oid: 856,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int84le",
        oid: 478,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int48ge",
        oid: 857,
        result: DataType::Bool,
    },
    Builtin {
        key: "pg_catalog\0int84ge",
        oid: 479,
        result: DataType::Bool,
    },
];

pub(super) fn by_key(key: &str) -> Option<&'static Builtin> {
    BUILTINS
        .iter()
        .chain(MIXED_INTEGER_BUILTINS)
        .find(|builtin| builtin.key == key)
}

pub(super) fn legacy_create_was_noop(key: &str) -> bool {
    MIXED_INTEGER_BUILTINS
        .iter()
        .any(|builtin| builtin.key == key)
}

impl Builtin {
    pub(super) fn name(&self) -> &str {
        spg_sql::namespace::bare_of(self.key)
    }

    pub(super) fn call(&self, args: &[Value<'_>]) -> Result<Option<Value<'static>>, EvalError> {
        crate::eval::functions::operator_call::call(self.name(), args)
    }
}

pub(super) fn resolve(
    engine: &Engine,
    name: &str,
    args: &[String],
) -> Result<Option<String>, EngineError> {
    let bare = spg_sql::namespace::bare_of(name);
    let Some(builtin) = BUILTINS
        .iter()
        .chain(MIXED_INTEGER_BUILTINS)
        .find(|builtin| builtin.name() == bare)
    else {
        return Ok(None);
    };
    Ok(crate::system_catalog::builtin_function(name, Some(args))?
        .filter(|(oid, _)| *oid == builtin.oid && !engine.builtin_taken(*oid))
        .map(|_| String::from(builtin.key)))
}
