//! How a built-in type shows where a user type or row type of its name
//! comes first on the search path.

use alloc::string::String;

use spg_storage::{Catalog, Value};

use super::FIRST_USER_OID;

/// A built-in type's name `shown`, its array's with `[]`, as the search
/// path shows it: with `pg_catalog` where a user type or row type of the
/// same name comes first on the path, as PostgreSQL 18.6 writes
/// `pg_catalog.text` under `search_path = s, pg_catalog` with a type
/// `s.text`, and `pg_catalog."char"` with a type `s."char"`. A type with
/// an SQL name of its own (`integer`, `numeric`, `interval`, `bit`,
/// `json`) is never qualified.
fn built_in_shown(cat: &Catalog, shown: &str) -> String {
    let shown = shown.strip_prefix("pg_catalog.").unwrap_or(shown);
    let stem = shown.strip_suffix("[]").unwrap_or(shown);
    let quoted = stem.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
    let name = quoted.unwrap_or(stem);
    let own = (quoted.is_some() || !spg_sql::keywords::is_keyword_type(name))
        && crate::system_catalog::builtin_type_oid(name)
            .is_some_and(|oid| crate::system_catalog::builtin_typname(oid) == Some(name));
    let shadowed = own
        && (cat.schemas_before_catalog().iter()).any(|s| {
            let k = spg_sql::namespace::qualified_key(s, name);
            cat.user_type_key(&k).is_some() || cat.row_type_oid(&k).is_some()
        });
    if shadowed {
        alloc::format!("pg_catalog.{shown}")
    } else {
        String::from(shown)
    }
}

/// The name `format_type` gives the built-in type `oid` where it has an
/// SQL name or a name of its own, shown as [`built_in_shown`] shows it.
pub(crate) fn built_in_name(cat: Option<&Catalog>, oid: i64) -> Option<String> {
    let name = crate::conversions::regtype_oid_to_name_owned(oid)?;
    Some(cat.map_or_else(|| name.clone(), |cat| built_in_shown(cat, &name)))
}

/// A `regtype` value of a built-in type, named as [`built_in_shown`] names it.
pub(crate) fn built_in_regtype(v: Value<'static>, cat: Option<&Catalog>) -> Value<'static> {
    match (v, cat) {
        (Value::RegType(oid, name), Some(cat)) if (1..FIRST_USER_OID).contains(&oid) => {
            Value::RegType(oid, built_in_shown(cat, &name).into())
        }
        (v, _) => v,
    }
}
