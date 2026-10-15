//! A table's or view's row type. PostgreSQL gives every table, view and
//! materialized view a composite type of the same name (`pg_class.reltype`).
//!
//! The type's oid here is the relation's own. An oid only has to be unique
//! within one catalog; user types and relations take theirs from one
//! counter and built-in types sit below 16384, so no other type has it.
//! Renames, schema moves and drops follow the relation with nothing stored.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass};

/// Whether `oid` is a relation that has a row type.
fn has_row_type(cat: &Catalog, oid: i64) -> bool {
    u32::try_from(oid).is_ok_and(|o| {
        [OidClass::Table, OidClass::View]
            .into_iter()
            .any(|class| cat.object_for_oid(class, o).is_some())
    })
}

/// The name `regtype` shows for the row type with this oid: the
/// relation's, qualified when the search path would not reach it.
pub(crate) fn row_type_name(cat: &Catalog, oid: i64) -> Option<String> {
    if !has_row_type(cat, oid) {
        return None;
    }
    super::relation_display_for_oid(cat, oid)
}

/// The row type a written type name names: a table or view the name
/// reaches, as `::regclass` would find it.
pub(crate) fn row_type_oid(cat: &Catalog, written: &str) -> Option<i64> {
    let key = spg_sql::namespace::key_from_text(written);
    let oid = crate::eval::regclass_oid_for(cat, &key, written.contains('.'))?;
    has_row_type(cat, oid).then_some(oid)
}

/// The catalog key of the relation whose row type `written` names.
pub(crate) fn row_type_key(cat: &Catalog, written: &str) -> Option<String> {
    let oid = u32::try_from(row_type_oid(cat, written)?).ok()?;
    [OidClass::Table, OidClass::View]
        .into_iter()
        .find_map(|class| cat.object_for_oid(class, oid))
        .map(String::from)
}

/// Every row type this database lists: the relation's key and oid.
pub(crate) fn row_types(cat: &Catalog) -> Vec<(String, i64)> {
    let tables = cat.table_names().into_iter().filter_map(|key| {
        let oid = cat.oid_of(OidClass::Table, &key)?;
        Some((key, i64::from(oid)))
    });
    let views = cat.views_all().keys().filter_map(|key| {
        let oid = cat.oid_of(OidClass::View, key)?;
        Some((key.clone(), i64::from(oid)))
    });
    tables
        .chain(views)
        .filter(|(key, _)| cat.in_current_database(key) && cat.listed_name(key).is_some())
        .collect()
}

/// `v::regtype` when `v` names a row type: by oid, or by a name that is
/// no built-in type (`pg_catalog` comes first on every path).
pub(crate) fn as_regtype(
    cat: &Catalog,
    v: &spg_storage::Value<'_>,
) -> Option<spg_storage::Value<'static>> {
    use spg_storage::Value;
    let oid = match v {
        Value::Int(n) => i64::from(*n),
        Value::BigInt(n) => *n,
        Value::Text(name) if crate::conversions::regtype_canonical_name(name.trim()).is_none() => {
            row_type_oid(cat, name.trim())?
        }
        _ => return None,
    };
    Some(Value::RegType(oid, row_type_name(cat, oid)?.into()))
}

/// The `pg_type` rows of [`row_types`], `build` making one for an oid and
/// a name the way the built-in rows are made.
pub(crate) fn pg_type_rows(
    cat: &Catalog,
    roles: &crate::role_directory::RoleDirectory,
    build: impl Fn(i64, &str) -> spg_storage::Row<'static>,
) -> Vec<spg_storage::Row<'static>> {
    use spg_storage::Value;
    row_types(cat)
        .into_iter()
        .filter_map(|(key, oid)| {
            let mut r = build(oid, cat.listed_name(&key)?);
            let owner = match cat.get_by_key(&key) {
                Some(t) => t.schema().owner.as_deref(),
                None => cat.object_owner(spg_storage::NonTableKind::View, &key),
            };
            r.values[2] = Value::BigInt(super::namespace_oid_for_relname(cat, &key));
            r.values[3] = Value::BigInt(roles.owner_oid(owner));
            // typrelid
            r.values[11] = Value::BigInt(oid);
            Some(r)
        })
        .collect()
}
