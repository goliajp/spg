//! `pg_event_trigger`'s rows.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Row, Value};

/// `pg_event_trigger`'s rows.
pub(crate) fn pg_event_trigger_rows(
    cat: &spg_storage::Catalog,
    roles: &crate::role_directory::RoleDirectory,
) -> Vec<Row<'static>> {
    let oid_of = |class, key: &str| cat.oid_of(class, key).map_or(0, i64::from);
    cat.event_triggers()
        .map(|(name, d)| {
            let tags = if d.tags.is_empty() {
                Value::Null
            } else {
                Value::TextArray(d.tags.iter().cloned().map(Some).collect())
            };
            Row::new(alloc::vec![
                Value::BigInt(oid_of(spg_storage::OidClass::EventTrigger, name)),
                Value::text(String::from(name)),
                Value::text(d.event.clone()),
                Value::BigInt(roles.owner_oid(Some(&d.owner))),
                Value::BigInt(oid_of(spg_storage::OidClass::Function, &d.function)),
                Value::text(String::from(char::from(d.enabled))),
                tags,
            ])
        })
        .collect()
}
