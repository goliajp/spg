use alloc::string::String;

use spg_storage::Catalog;

/// A relation's catalog key as SQL that reads back to it whatever the
/// search path.
pub(crate) fn key_sql(key: &str) -> String {
    if key.starts_with(Catalog::INTERNAL_NAME_MARKER) {
        return alloc::format!("\"{}\"", key.replace('"', "\"\""));
    }
    spg_sql::namespace::written_sql(key, true)
}

pub(crate) fn relation_sql(cat: &Catalog, name: &str) -> String {
    let key = cat
        .get(name)
        .map_or_else(|| name.into(), |t| t.schema().name.clone());
    if key.starts_with(Catalog::INTERNAL_NAME_MARKER) {
        return alloc::format!("\"{}\"", key.replace('"', "\"\""));
    }
    spg_sql::namespace::written_sql(&key, true)
}
