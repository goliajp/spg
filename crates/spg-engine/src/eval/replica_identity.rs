//! `pg_get_replica_identity_index(regclass)`: the index a table's replica
//! identity uses, its primary key's under DEFAULT, NULL under FULL or
//! NOTHING or when the chosen index is gone.

use spg_sql::ast::ReplicaIdentity;
use spg_storage::Value;

use super::{EvalContext, EvalError};

pub(super) fn identity_index(
    arg: Option<&Value<'_>>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let (Some(cat), Some(arg)) = (ctx.catalog, arg) else {
        return Ok(Value::Null);
    };
    let Some(oid) = super::relation_size::oid_of(cat, arg)? else {
        return Ok(Value::Null);
    };
    let Some(key) = crate::system_catalog::relation_key_for_oid(cat, oid) else {
        return Ok(Value::Null);
    };
    let Some(t) = cat.get_by_key(&key) else {
        return Ok(Value::Null);
    };
    let found = crate::system_catalog::catalog_indexes(cat)
        .into_iter()
        .filter(|ci| ci.table == key)
        .find(|ci| match &t.schema().replica_identity {
            ReplicaIdentity::Default => ci.is_primary,
            ReplicaIdentity::Index(name) => ci.key_name == *name,
            ReplicaIdentity::Full | ReplicaIdentity::Nothing => false,
        })
        .map_or(Value::Null, |ci| Value::RegClass(ci.oid, ci.name.into()));
    Ok(found)
}
