//! A collation as information_schema names it, as PostgreSQL 18.6 does:
//! the pg_collation row's schema and name, so a collation `CREATE
//! COLLATION` made is named in its own schema, not by the locale it
//! performs.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, is_qualified, schema_of};
use spg_storage::{Catalog, OidClass, Row, Value};

/// The `collation_schema` and `collation_name` of a collation stored as
/// `name` (a key, a built-in's name, or the locale a user collation keyed
/// by `oid` performs).
pub(crate) fn schema_and_name(
    cat: &Catalog,
    name: &str,
    oid: Option<u32>,
) -> (Value<'static>, Value<'static>) {
    let made = oid.and_then(|o| cat.object_for_oid(OidClass::Collation, o));
    let key = made.or_else(|| {
        let user = is_qualified(name)
            || (cat.collation(name).is_some() && crate::ddl::collations::builtin(name).is_none());
        user.then_some(name)
    });
    let (schema, bare) = key.map_or(("pg_catalog", name), |k| (schema_of(k), bare_of(k)));
    (
        Value::text(String::from(schema)),
        Value::text(String::from(bare)),
    )
}

/// Each collation `collations` and `collation_character_set_applicability`
/// list, as its schema and name: the built-ins, then the ones made here.
pub(crate) fn published(cat: &Catalog) -> Vec<(String, String)> {
    let builtins = crate::collation_catalog::PG_COLLATIONS
        .iter()
        .filter(|(_, name, provider, ..)| *provider == "d" || crate::collate::is_supported(name))
        .map(|(_, name, ..)| (String::from("pg_catalog"), String::from(*name)));
    let made = cat.collations().map(|c| {
        (
            String::from(schema_of(&c.key)),
            String::from(bare_of(&c.key)),
        )
    });
    builtins.chain(made).collect()
}

/// The rows of `collations` (`tail` NO PAD) or of
/// `collation_character_set_applicability` (`tail` NULL, NULL, UTF8).
pub(crate) fn rows(
    cat: &Catalog,
    catalog_name: &str,
    tail: &[Value<'static>],
) -> Vec<Row<'static>> {
    published(cat)
        .into_iter()
        .map(|(schema, name)| {
            let mut values = alloc::vec![
                Value::text(String::from(catalog_name)),
                Value::text(schema),
                Value::text(name),
            ];
            values.extend(tail.iter().cloned());
            Row::new(values)
        })
        .collect()
}
