//! `pg_database_size`: the database a name or an oid reaches, and the
//! bytes it occupies.

use spg_storage::Value;

use crate::Engine;
use crate::eval::EvalError;

/// PostgreSQL 18.6's answer for `arg`: NULL for NULL, an error for a
/// database that does not exist, else the bytes on disk the host reports
/// (all of SPG's databases share one data file), or, without a host, the
/// bytes of the rows held.
pub(crate) fn database_size(engine: &Engine, arg: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let names = crate::system_catalog::database_names(engine);
    let by_oid = |oid: i64| {
        let at = oid - crate::system_catalog::CONNECTED_DATABASE_OID;
        match usize::try_from(at).ok().filter(|i| *i < names.len()) {
            Some(_) => Ok(()),
            None => Err(alloc::format!("database with OID {oid} does not exist")),
        }
    };
    let found = match arg {
        Value::Null => return Ok(Value::Null),
        Value::Int(n) => by_oid(i64::from(*n)),
        Value::BigInt(n) => by_oid(*n),
        v => {
            let name = crate::eval::value_to_text(v);
            if names.iter().any(|n| *n == name) {
                Ok(())
            } else {
                Err(alloc::format!("database \"{name}\" does not exist"))
            }
        }
    };
    found.map_err(|detail| EvalError::TypeMismatch { detail })?;
    let bytes =
        crate::host::disk_bytes().unwrap_or_else(|| engine.active_catalog().hot_tier_bytes());
    Ok(Value::BigInt(i64::try_from(bytes).unwrap_or(i64::MAX)))
}
