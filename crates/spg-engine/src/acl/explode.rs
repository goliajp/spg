//! `aclexplode(aclitem[])`: one row per privilege an ACL grants, in the
//! order PostgreSQL lists the bits.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::{Engine, EngineError};

/// The columns `aclexplode` returns.
pub(crate) fn schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("grantor", DataType::Oid, true),
        ColumnSchema::new("grantee", DataType::Oid, true),
        ColumnSchema::new("privilege_type", DataType::Text, true),
        ColumnSchema::new("is_grantable", DataType::Bool, true),
    ]
}

/// The rows of `aclexplode` over `items`, each `grantee=privs/grantor`
/// (an empty grantee is PUBLIC, oid 0).
pub(crate) fn rows(
    engine: &Engine,
    items: &[Option<String>],
) -> Result<Vec<Row<'static>>, EngineError> {
    let roles = crate::role_directory::RoleDirectory::of(engine);
    let oid = |name: &str| -> Result<i64, EngineError> {
        if name.is_empty() {
            return Ok(0);
        }
        roles.oid_of(name.trim_matches('"')).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("role \"{name}\" does not exist"))
        })
    };
    let mut out = Vec::new();
    for item in items.iter().flatten() {
        let Some((grantee, rest)) = item.split_once('=') else {
            continue;
        };
        let (privs, grantor) = rest.rsplit_once('/').unwrap_or((rest, ""));
        let (grantee, grantor) = (oid(grantee)?, oid(grantor)?);
        for (bit, letter) in super::words::PRIV_LETTERS {
            let Some(at) = privs.find(letter) else {
                continue;
            };
            let grantable = privs[at + letter.len_utf8()..].starts_with('*');
            out.push(Row::new(alloc::vec![
                Value::BigInt(grantor),
                Value::BigInt(grantee),
                Value::text(super::priv_word(bit)),
                Value::Bool(grantable),
            ]));
        }
    }
    Ok(out)
}
