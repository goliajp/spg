//! A table's or view's row type. PostgreSQL gives every table, view and
//! materialized view a composite type of the same name, with an oid of its
//! own (`pg_class.reltype`; `pg_type.typrelid` points back): the relation's
//! oid names no type, so `format_type` of it is `???`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass};

/// The key of the relation whose row type has this oid.
fn relation_of_row_type(cat: &Catalog, oid: i64) -> Option<&str> {
    cat.object_for_oid(OidClass::RowType, u32::try_from(oid).ok()?)
}

/// The oid of the relation keyed `key`.
fn relation_oid(cat: &Catalog, key: &str) -> Option<i64> {
    let oid = cat
        .oid_of(OidClass::Table, key)
        .or_else(|| cat.oid_of(OidClass::View, key));
    oid.map(i64::from)
}

/// The name `regtype` shows for the row type with this oid: the
/// relation's, qualified when the search path would not reach it or a
/// built-in type of its name comes first.
pub(crate) fn row_type_name(cat: &Catalog, oid: i64) -> Option<String> {
    let key = relation_of_row_type(cat, oid)?;
    // a built-in type of the relation's name comes first, as for any type
    if crate::reg_names::shadows_built_in(cat, key) == Some(false) {
        let q = crate::eval::strings::pg_quote_ident;
        if crate::sequence::names::temp_prefix(key).is_some() {
            let bare = crate::sequence::names::logical_name(key);
            return Some(alloc::format!("pg_temp.{}", q(bare)));
        }
        let (schema, bare) = (
            spg_sql::namespace::schema_of(key),
            spg_sql::namespace::bare_of(key),
        );
        return Some(alloc::format!("{}.{}", q(schema), q(bare)));
    }
    super::relation_display_for_oid(cat, relation_oid(cat, key)?)
}

/// The row type a written type name names: a table or view the name
/// reaches, as `::regclass` would find it.
pub(crate) fn row_type_oid(cat: &Catalog, written: &str) -> Option<i64> {
    cat.row_type_oid(&row_type_key(cat, written)?)
        .map(i64::from)
}

/// The catalog key of the relation whose row type `written` names.
pub(crate) fn row_type_key(cat: &Catalog, written: &str) -> Option<String> {
    use spg_sql::namespace::{bare_of, is_qualified, key_from_text, qualified_key, schema_of};
    // `pg_catalog.t` names a built-in only; keying drops the schema, which
    // would reach a public relation of that name
    let schema = match written.rsplit_once('.') {
        Some((s, _)) => Some(s.trim().trim_matches('"')),
        None => is_qualified(written).then(|| schema_of(written)),
    };
    if schema.is_some_and(|s| s.eq_ignore_ascii_case("pg_catalog")) {
        return None;
    }
    // a cast target arrives as a key that keeps its written schema (`public\0t`)
    let (key, qualified) = if is_qualified(written) {
        (qualified_key(schema_of(written), bare_of(written)), true)
    } else if cat.keyword_type_is_built_in(&written.to_ascii_lowercase()) {
        // `numeric` unquoted is the built-in, whatever relation the path holds
        return None;
    } else {
        (key_from_text(written), written.contains('.'))
    };
    let oid = crate::eval::regclass_oid_for(cat, &key, qualified)?;
    let oid = u32::try_from(oid).ok()?;
    // a schema written other than pg_temp names none of the session's temporary relations;
    // a temporary relation's own key, which SPG writes for its row type, names it
    let written_schema = written
        .rsplit_once('.')
        .map(|(s, _)| s.trim_matches('"'))
        .or_else(|| is_qualified(written).then(|| schema_of(written)));
    let temp_ok = written_schema.is_none_or(|s| s.starts_with("pg_temp"))
        || crate::sequence::names::temp_prefix(&key).is_some();
    [OidClass::Table, OidClass::View]
        .into_iter()
        .find_map(|class| cat.object_for_oid(class, oid))
        .filter(|key| cat.row_type_oid(key).is_some())
        .filter(|key| temp_ok || crate::sequence::names::temp_prefix(key).is_none())
        .map(String::from)
}

/// [`row_type_key`] for a type name as a cast or a declaration writes it:
/// a built-in's name written bare is the built-in, which the parser
/// qualified where the search path reaches a relation of that name first.
pub(crate) fn type_row_key(cat: &Catalog, written: &str) -> Option<String> {
    if crate::reg_names::bare_built_in_name(written, false) {
        return None;
    }
    row_type_key(cat, written)
}

/// Every row type this database lists: the relation's key and oid, and
/// the row type's oid.
pub(crate) fn row_types(cat: &Catalog) -> Vec<(String, i64, i64)> {
    let keys = cat
        .table_names()
        .into_iter()
        .chain(cat.views_all().keys().cloned());
    keys.filter(|key| cat.in_current_database(key) && cat.listed_name(key).is_some())
        .filter_map(|key| {
            let (rel, ty) = (relation_oid(cat, &key)?, cat.row_type_oid(&key)?);
            Some((key, rel, i64::from(ty)))
        })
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
        .filter_map(|(key, rel, oid)| {
            let mut r = build(oid, cat.listed_name(&key)?);
            let owner = match cat.get_by_key(&key) {
                Some(t) => t.schema().owner.as_deref(),
                None => cat.object_owner(spg_storage::NonTableKind::View, &key),
            };
            r.values[2] = Value::BigInt(super::namespace_oid_for_relname(cat, &key));
            r.values[3] = Value::BigInt(roles.owner_oid(owner));
            // typrelid, typarray
            r.values[11] = Value::BigInt(rel);
            r.values[14] = Value::BigInt(cat.array_type_oid(&key).map_or(0, i64::from));
            Some(r)
        })
        .collect()
}

/// The row type a cast `e` names (`ROW(…)::t`), as `pg_typeof` shows it.
pub(crate) fn cast_type_name(cat: &Catalog, e: &spg_sql::ast::Expr) -> Option<String> {
    let spg_sql::ast::Expr::Cast {
        target: spg_sql::ast::CastTarget::Named(n),
        ..
    } = e
    else {
        return None;
    };
    let oid = cat.row_type_oid(&type_row_key(cat, n)?)?;
    row_type_name(cat, i64::from(oid))
}

/// PostgreSQL's refusal of a cast of `v` to the row type of the relation
/// `key`, the type named as `regtype` shows it.
pub(crate) fn cast_refused(cat: &Catalog, v: &spg_storage::Value<'_>, key: &str) -> String {
    let shown = row_type_oid(cat, key)
        .and_then(|oid| row_type_name(cat, oid))
        .unwrap_or_else(|| spg_sql::namespace::display_key(key));
    let from = crate::eval::strings::pg_typeof_name(v);
    alloc::format!("cannot cast type {from} to {shown}")
}
