//! The FROM item a whole-row reference names.

use spg_sql::namespace::{bare_of, is_qualified};
use spg_storage::ColumnSchema;

/// The FROM item a bare name refers to as a whole row: one named so, or an
/// unaliased `schema.table`. A single item is the scan's alias; a join
/// qualifies each column with its item's name.
pub(crate) fn whole_row_item<'a>(
    alias: Option<&'a str>,
    columns: &'a [ColumnSchema],
    name: &str,
) -> Option<&'a str> {
    let named = |item: &str| item == name || (is_qualified(item) && bare_of(item) == name);
    if let Some(alias) = alias.filter(|a| named(a)) {
        return Some(alias);
    }
    columns
        .iter()
        .filter_map(|s| s.name.rsplit_once('.').map(|(item, _)| item))
        .find(|item| named(item))
}
