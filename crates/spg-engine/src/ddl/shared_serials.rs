//! The sequence behind a serial column: a child gets its parent's — by
//! inheritance or as a partition — so the hierarchy hands out each value
//! once, and a renamed table keeps the one it had, as on PostgreSQL.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema};

use crate::Engine;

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

/// `cols` as a table that INHERITS from theirs has them: an identity is the
/// parent's alone.
pub(super) fn without_identity(cols: &[ColumnSchema]) -> Vec<ColumnSchema> {
    let mut cols = cols.to_vec();
    for col in cols.iter_mut().filter(|c| c.identity.is_some()) {
        col.identity = None;
        col.auto_increment = false;
        col.default_text = None;
    }
    cols
}

impl Engine {
    /// Before `table` is renamed: each serial column's implied sequence,
    /// named after the table, becomes a sequence of its own that its
    /// default names, so the rename leaves it where it is.
    pub(super) fn freeze_serial_sequences(&mut self, table: &str) {
        // a MySQL table's counter is the table's own, whatever its name
        if self.sess().speaks_mysql {
            return;
        }
        let Some(t) = self.active_catalog().get(table) else {
            return;
        };
        let key = t.schema().name.clone();
        let serials: Vec<String> = t
            .schema()
            .columns
            .iter()
            .filter(|c| c.auto_increment && c.default_text.is_none())
            .map(|c| c.name.clone())
            .collect();
        for col in serials {
            let seq = alloc::format!("{key}_{col}_seq");
            self.ensure_implicit_sequence(&seq);
            let text = alloc::format!(
                "nextval('{}'::regclass)",
                spg_sql::namespace::display_key(&seq)
            );
            if let Some(c) = self
                .active_catalog_mut()
                .get_mut(&key)
                .and_then(|t| t.schema_mut().columns.iter_mut().find(|c| c.name == col))
            {
                c.default_text = Some(text);
            }
        }
    }
}
