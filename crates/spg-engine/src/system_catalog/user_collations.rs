//! `pg_collation` rows for the collations `CREATE COLLATION` made.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass, Row, Value};

use crate::role_directory::RoleDirectory;

pub(crate) fn rows(cat: &Catalog, roles: &RoleDirectory) -> Vec<Row<'static>> {
    let text = |v: &Option<String>| v.clone().map_or(Value::Null, Value::text);
    cat.collations()
        .map(|c| {
            Row::new(alloc::vec![
                Value::BigInt(cat.oid_of(OidClass::Collation, &c.key).map_or(0, i64::from)),
                Value::text(String::from(spg_sql::namespace::bare_of(&c.key))),
                Value::BigInt(super::namespace_oid_for_relname(cat, &c.key)),
                Value::BigInt(roles.owner_oid(c.owner.as_deref())),
                Value::Char1(c.provider),
                Value::Bool(c.deterministic),
                Value::Int(c.encoding),
                text(&c.collate),
                text(&c.ctype),
                text(&c.locale),
                Value::Null,
                text(&c.version),
            ])
        })
        .collect()
}
