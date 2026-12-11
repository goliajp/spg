//! How a built-in type shows where a user type or row type of its name
//! comes first on the search path.

use alloc::string::String;

use spg_storage::{Catalog, Value};

use super::FIRST_USER_OID;

/// What comes first on the search path ahead of the built-in type `name`:
/// `Some(true)` a relation's row type (the session's temporary relation
/// where the path searches `pg_temp` ahead of `pg_catalog`), `Some(false)`
/// a user type, `None` nothing.
fn shadowing(cat: &Catalog, name: &str) -> Option<bool> {
    let temp = !cat.temp_types_after_catalog()
        && (cat.temp_name_for(name))
            .is_some_and(|m| cat.row_type_oid(&cat.in_this_database(&m)).is_some());
    let before = cat.schemas_before_catalog();
    let is_temp = |s: &String| s.eq_ignore_ascii_case("pg_temp");
    // not listed ahead of pg_catalog, pg_temp is searched first
    if temp && !before.iter().any(is_temp) {
        return Some(true);
    }
    for s in &before {
        if is_temp(s) {
            if temp {
                return Some(true);
            }
            continue;
        }
        let k = spg_sql::namespace::qualified_key(s, name);
        if cat.typename_key(&k).is_some() {
            return Some(false);
        }
        if cat.row_type_oid(&k).is_some() {
            return Some(true);
        }
    }
    None
}

/// The built-in type name `shown` without `pg_catalog.` and `[]`, when it
/// is a type's own name a keyword does not spell (`text`, `"char"`).
fn own_name(shown: &str) -> Option<&str> {
    let shown = shown.strip_prefix("pg_catalog.").unwrap_or(shown);
    let stem = shown.strip_suffix("[]").unwrap_or(shown);
    let quoted = stem.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
    let name = quoted.unwrap_or(stem);
    let own = (quoted.is_some() || !spg_sql::keywords::is_keyword_type(name))
        && crate::system_catalog::builtin_type_oid(name)
            .is_some_and(|oid| crate::system_catalog::builtin_typname(oid) == Some(name));
    own.then_some(name)
}

/// A built-in type's name `shown`, its array's with `[]`, as the search
/// path shows it: with `pg_catalog` where a user type or row type of the
/// same name comes first on the path, as PostgreSQL 18.6 writes
/// `pg_catalog.text` under `search_path = s, pg_catalog` with a type
/// `s.text`, and `pg_catalog."char"` with a type `s."char"`. A type with
/// an SQL name of its own (`integer`, `numeric`, `interval`, `bit`,
/// `json`) is never qualified.
fn built_in_shown(cat: &Catalog, shown: &str) -> String {
    let bare = shown.strip_prefix("pg_catalog.").unwrap_or(shown);
    match own_name(shown).and_then(|name| shadowing(cat, name)) {
        Some(_) => alloc::format!("pg_catalog.{bare}"),
        None => String::from(bare),
    }
}

/// [`built_in_shown`] where a relation's row type shadows the built-in. A
/// value of a user enum or domain of the name reads as the built-in it is
/// stored as, so a name a user type shadows could be either and is left.
pub(crate) fn built_in_shown_by_relation(cat: &Catalog, shown: &str) -> String {
    match own_name(shown).and_then(|name| shadowing(cat, name)) {
        Some(true) => built_in_shown(cat, shown),
        _ => String::from(shown),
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

/// Whether `name`, written bare and unquoted, is a built-in type's name. A
/// relation of that name reaches a cast only where the parser read the
/// name in the relation's schema, which it does where the search path
/// lists that schema ahead of `pg_catalog`.
pub(crate) fn bare_built_in_name(name: &str, mysql: bool) -> bool {
    !mysql
        && !name.bytes().any(|b| b.is_ascii_uppercase())
        && crate::eval::cast::builtin_target_resolves(name, mysql)
}
