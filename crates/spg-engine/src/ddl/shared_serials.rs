//! A serial column a child gets from its parent — by inheritance or as a
//! partition — numbers from the parent's sequence, as on PostgreSQL, so the
//! hierarchy hands out each value once.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema};

/// `parent`'s columns as a child of it has them: a serial that counts in
/// `parent`'s implicit sequence names that sequence as its default.
pub(crate) fn shared_serials(
    cat: &Catalog,
    parent: &str,
    mut cols: Vec<ColumnSchema>,
) -> Vec<ColumnSchema> {
    for col in cols
        .iter_mut()
        .filter(|c| c.auto_increment && c.default_text.is_none())
    {
        let name = cat.listed_name(parent).unwrap_or(parent);
        let seq = spg_sql::namespace::qualified_key(
            cat.listed_schema(parent),
            &alloc::format!("{name}_{}_seq", col.name),
        );
        let text: String = alloc::format!(
            "nextval('{}'::regclass)",
            spg_sql::namespace::display_key(&seq)
        );
        col.default_text = Some(text);
    }
    cols
}
