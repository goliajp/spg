//! A collation as a derivation meets it: by its name, or a collation made
//! here by its OID, as PostgreSQL tells two collations apart even where
//! both are performed by the same name. The identity carries the name it
//! is performed by and the one a message shows, so neither needs the
//! catalog again.

use alloc::string::String;

use spg_storage::{Catalog, ColumnSchema, OidClass};

const MADE: char = '\u{1}';

/// The collation column `col` brings into an expression, as its identity.
pub(crate) fn of_column(col: &ColumnSchema, cat: Option<&Catalog>) -> Option<String> {
    let found = col.collation_oid.and_then(|oid| {
        let key = cat?.object_for_oid(OidClass::Collation, oid)?;
        let performed = col.collation_name.as_deref()?;
        Some(made(oid, performed, spg_sql::namespace::bare_of(key)))
    });
    found.or_else(|| crate::collate::column_implicit_collation(col))
}

/// The identity of the collation `CREATE COLLATION` made with `oid`,
/// performed by `performed` and shown as `shown`.
pub(crate) fn made(oid: u32, performed: &str, shown: &str) -> String {
    alloc::format!("{MADE}{oid}{MADE}{performed}{MADE}{shown}")
}

fn part(identity: &str, n: usize) -> &str {
    (identity.strip_prefix(MADE))
        .and_then(|rest| rest.split(MADE).nth(n))
        .unwrap_or(identity)
}

/// The OID of a collation `CREATE COLLATION` made, from its identity.
pub(crate) fn made_oid(identity: &str) -> Option<u32> {
    identity
        .strip_prefix(MADE)?
        .split(MADE)
        .next()?
        .parse()
        .ok()
}

/// Whether `named`, a key's own collation, is the one `written` names: the
/// same name, or the collation `CREATE COLLATION` made that `written`
/// reaches by its schema or along the search path.
pub(crate) fn names_same(cat: &Catalog, named: &str, written: &str) -> bool {
    use spg_sql::namespace::{bare_of, schema_of};
    let Some(key) = made_oid(named).and_then(|oid| cat.object_for_oid(OidClass::Collation, oid))
    else {
        return named.eq_ignore_ascii_case(written);
    };
    match written.rsplit_once(['.', spg_sql::namespace::SEP]) {
        Some((schema, bare)) => schema_of(key) == schema && bare_of(key) == bare,
        None => {
            let named_in = |s: &alloc::string::String| {
                cat.collations()
                    .any(|c| bare_of(&c.key) == written && cat.in_schema_here(&c.key, s))
            };
            bare_of(key) == written
                && (cat.effective_search_path().iter())
                    .find(|s| named_in(s))
                    .is_some_and(|s| cat.in_schema_here(key, s))
        }
    }
}

/// The name a collation is performed by.
pub(crate) fn performed(identity: &str) -> &str {
    part(identity, 1)
}

/// The name a message gives a collation.
pub(crate) fn shown(identity: &str) -> &str {
    part(identity, 2)
}
