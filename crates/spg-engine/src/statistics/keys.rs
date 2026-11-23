//! Which table a statistic belongs to: its OID, which a rename keeps and
//! a table made again under the same name does not. Filed by name, the
//! statistics of a dropped table became those of the next table given
//! its name, and a rename left the renamed table with none.

use alloc::format;
use alloc::string::String;

use spg_storage::{Catalog, OidClass};

use super::Statistics;

/// The key table `table_key`'s statistics are filed under.
#[must_use]
pub fn stat_key(cat: &Catalog, table_key: &str) -> Option<String> {
    cat.oid_of(OidClass::Table, table_key)
        .map(|oid| format!("#{oid}"))
}

/// The table a statistics key names, if it still exists.
#[must_use]
pub fn table_of<'c>(cat: &'c Catalog, key: &str) -> Option<&'c str> {
    let oid = key.strip_prefix('#')?.parse().ok()?;
    cat.object_for_oid(OidClass::Table, oid)
}

impl Statistics {
    /// A column of the table filed under `table` was renamed.
    pub(crate) fn rename_column(&mut self, table: &str, old: &str, new: &str) {
        let inner = alloc::sync::Arc::make_mut(&mut self.inner);
        if let Some(s) = inner.remove(&(table.into(), old.into())) {
            inner.insert((table.into(), new.into()), s);
        }
    }

    /// A column of the table filed under `table` was dropped.
    pub(crate) fn drop_column(&mut self, table: &str, column: &str) {
        alloc::sync::Arc::make_mut(&mut self.inner).remove(&(table.into(), column.into()));
    }

    /// Statistics read from an image that filed them by table name: file
    /// them by OID, and let go of those whose table is gone.
    pub(crate) fn file_by_oid(&mut self, cat: &Catalog) {
        let rekey = |name: &String| {
            if name.starts_with('#') {
                Some(name.clone())
            } else {
                stat_key(cat, name)
            }
        };
        let inner = core::mem::take(alloc::sync::Arc::make_mut(&mut self.inner));
        *alloc::sync::Arc::make_mut(&mut self.inner) = inner
            .into_iter()
            .filter_map(|((t, c), s)| Some(((rekey(&t)?, c), s)))
            .collect();
        self.modified_since = core::mem::take(&mut self.modified_since)
            .into_iter()
            .filter_map(|(t, n)| Some((rekey(&t)?, n)))
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statistics::ColumnStats;

    #[test]
    fn statistics_filed_by_name_are_filed_by_oid_on_load() {
        let mut cat = Catalog::new();
        cat.create_table(spg_storage::TableSchema::new(
            "t",
            alloc::vec![spg_storage::ColumnSchema::new(
                "a",
                spg_storage::DataType::Int,
                true
            )],
        ))
        .unwrap();
        let mut stats = Statistics::new();
        let one = ColumnStats {
            null_frac: 0.0,
            n_distinct: 1,
            histogram_bounds: alloc::vec::Vec::new(),
            rows: 0,
        };
        stats.set("t".into(), "a".into(), one.clone());
        stats.set("gone".into(), "a".into(), one);
        stats.record_modifications("t", 3);
        stats.file_by_oid(&cat);
        let key = stat_key(&cat, "t").unwrap();
        assert!(stats.get(&key, "a").is_some());
        assert_eq!(stats.len(), 1);
        assert_eq!(stats.modified_since_last_analyze(&key), 3);
    }
}
