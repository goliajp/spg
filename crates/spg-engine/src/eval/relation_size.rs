//! `pg_relation_size`, `pg_table_size`, `pg_indexes_size` and
//! `pg_total_relation_size`: what a relation occupies in SPG — its rows'
//! bytes, its indexes' resident bytes. A relation that stores nothing here
//! (a view, a synthesised catalog) weighs 0; SPG has no free space map,
//! visibility map, init fork or TOAST.

use alloc::string::String;

use spg_storage::{Catalog, Value};

use super::{EvalContext, EvalError};

/// The oid a size function's first argument names; `Ok(None)` for NULL or
/// an oid of nothing, a name of nothing refused as a regclass cast is.
pub(super) fn oid_of(cat: &Catalog, v: &Value<'_>) -> Result<Option<i64>, EvalError> {
    Ok(match v {
        Value::Null => None,
        Value::RegClass(oid, _) | Value::BigInt(oid) => Some(*oid),
        Value::Int(n) => Some(i64::from(*n)),
        Value::Text(name) => match super::regclass_name_to_oid(cat, name) {
            Some(oid) => Some(oid),
            None => {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("relation \"{name}\" does not exist"),
                });
            }
        },
        _ => None,
    })
}

/// The fork a two-argument `pg_relation_size` asks for; `None` for NULL.
fn fork(v: Option<&Value<'_>>) -> Result<Option<String>, EvalError> {
    let name = match v {
        None => return Ok(Some(String::from("main"))),
        Some(Value::Null) => return Ok(None),
        Some(other) => super::value_to_text(other),
    };
    if matches!(name.as_str(), "main" | "fsm" | "vm" | "init") {
        return Ok(Some(name));
    }
    Err(EvalError::Raised {
        sqlstate: "22023".into(),
        message: String::from(
            "invalid fork name\nHINT:  Valid fork names are \"main\", \"fsm\", \"vm\", and \"init\".",
        ),
    })
}

pub(super) fn relation_size(
    function: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let Some(cat) = ctx.catalog else {
        return Ok(Value::BigInt(0));
    };
    let Some(oid) = args.first().map(|v| oid_of(cat, v)).transpose()?.flatten() else {
        return Ok(Value::Null);
    };
    let Some(fork) = fork(args.get(1))? else {
        return Ok(Value::Null);
    };
    // a table: its rows, and its indexes
    if let Some(t) =
        crate::system_catalog::relation_key_for_oid(cat, oid).and_then(|key| cat.get_by_key(&key))
    {
        let heap = i64::try_from(t.hot_bytes()).unwrap_or(i64::MAX);
        let idx: i64 = t
            .indices()
            .iter()
            .map(|i| i64::try_from(i.kind.approx_resident_bytes()).unwrap_or(0))
            .sum();
        return Ok(Value::BigInt(match function {
            _ if fork != "main" => 0,
            "pg_relation_size" | "pg_table_size" => heap,
            "pg_indexes_size" => idx,
            _ => heap + idx,
        }));
    }
    // an index: its own entries, and no indexes of its own
    if let Some(ci) = crate::system_catalog::catalog_indexes(cat)
        .into_iter()
        .find(|ci| ci.oid == oid)
    {
        let own = cat
            .get_by_key(&ci.table)
            .and_then(|t| t.indices().iter().find(|i| i.name == ci.key_name))
            .map_or(0, |i| {
                i64::try_from(i.kind.approx_resident_bytes()).unwrap_or(0)
            });
        return Ok(Value::BigInt(match function {
            _ if fork != "main" => 0,
            "pg_indexes_size" => 0,
            _ => own,
        }));
    }
    // a relation that stores nothing here, or no relation at all
    Ok(
        if crate::system_catalog::relation_name_for_oid(cat, oid).is_some()
            || spg_sql::catalog_registry::is_catalog_relation_oid(oid)
            || spg_sql::catalog_registry::information_schema_relation_for_oid(oid).is_some()
        {
            Value::BigInt(0)
        } else {
            Value::Null
        },
    )
}
